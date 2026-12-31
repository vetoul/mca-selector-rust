//! Keep the compact layout usable across locales without grabbing the
//! desktop or requiring access to any Minecraft saves.
use super::{help::Updates, *};
use anyhow::{Result, ensure};
use raw_window_handle::{HasWindowHandle, RawWindowHandle, Win32WindowHandle};
use std::time::{Duration, Instant};

#[path = "low_detail_tests.rs"]
mod low_detail;

fn key(text: &'static str) -> KeyDownEvent {
    KeyDownEvent {
        keystroke: Keystroke::parse(text).unwrap(),
        is_held: false,
        prefer_character_input: false,
    }
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_help_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_HELP_FRAMES", help_views)
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_startup_settings_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_SETTINGS_FRAMES", |cx, handle, output| {
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                studio.update(cx, |s, cx| {
                    ui_language::set(index);
                    s.key(&key("ctrl-,"), window, cx);
                });
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
                let s = studio.read(cx);
                ensure!(s.world.is_none() && s.sidebar == Sidebar::Settings && !s.busy);
                let panel = s.panel_scroll(ScrollPanel::Settings);
                ensure!(
                    panel.bounds().size.height > px(450.) && panel.max_offset().y == px(0.),
                    "Settings overflow in {}",
                    lang.code
                );
                let frame = window.render_to_image()?;
                ensure!(frame.width() >= 880 && frame.height() >= 680);
                if let Some(dir) = &output {
                    frame.save(dir.join(format!("{}.png", lang.code)))?;
                }
                studio.update(cx, |s, cx| s.key(&key("escape"), window, cx));
                ensure!(studio.read(cx).sidebar == Sidebar::Main);
                Ok(())
            })??;
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_tags_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_TAG_FRAMES", tag_views)
}

fn compact_window(
    env: &str,
    exercise: fn(&mut AsyncApp, AnyWindowHandle, Option<PathBuf>) -> Result<()>,
) -> Result<()> {
    compact_async(env, async move |cx, handle, output| {
        exercise(cx, handle, output)
    })
}

// Check the creating thread as Windows can reuse an HWND in another process
// as soon as it is destroyed. This runs on the same thread before and after run().
fn owns_window(handle: Win32WindowHandle) -> bool {
    use windows_sys::Win32::{
        System::Threading::GetCurrentThreadId, UI::WindowsAndMessaging::GetWindowThreadProcessId,
    };

    // SAFETY: The OS validates the handle. A null process ID pointer requests
    // only the thread ID, which is zero for a destroyed window.
    unsafe {
        GetWindowThreadProcessId(handle.hwnd.get() as _, std::ptr::null_mut())
            == GetCurrentThreadId()
    }
}

fn native_window(window: &Window) -> Result<Win32WindowHandle> {
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)?.as_raw() else {
        anyhow::bail!("Expected a Win32 window");
    };
    ensure!(
        owns_window(handle),
        "Expected a live window on the UI thread"
    );
    Ok(handle)
}

pub(super) fn compact_async<'a>(
    env: impl Into<Option<&'a str>>,
    exercise: impl AsyncFnOnce(&mut AsyncApp, AnyWindowHandle, Option<PathBuf>) -> Result<()> + 'static,
) -> Result<()> {
    let output = env.into().and_then(std::env::var_os).map(PathBuf::from);
    if let Some(dir) = &output {
        std::fs::create_dir(dir)?;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    gpui_platform::application().run(move |cx| {
        let target = size(px(880.), px(680.));
        let task = cx.open_window(
            WindowOptions {
                show: false,
                focus: false,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, target, cx))),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Studio::empty(None, window, cx)),
        );
        cx.spawn(async move |cx| {
            let result: Result<Win32WindowHandle> = async {
                let handle = task.await?.into();
                // Windows delivers the initial placement and GPUI's resize
                // asynchronously. Recheck the drawable area after a second
                // event-loop turn before exercising any controls.
                let timeout = Instant::now();
                let mut matched = false;
                let mut next_request = Duration::ZERO;
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                    let elapsed = timeout.elapsed();
                    let (actual, scale) = cx.update_window(handle, |_, window, _| {
                        let actual = window.viewport_size();
                        if actual != target && elapsed >= next_request {
                            window.resize(target);
                            next_request = elapsed + Duration::from_millis(500);
                        }
                        (actual, window.scale_factor())
                    })?;
                    if actual == target && matched {
                        break;
                    }
                    matched = actual == target;
                    // A busy event loop can deliver the first correct size
                    // after the deadline. Allow its one confirmation turn.
                    // A mismatch on that turn still times out immediately.
                    ensure!(
                        matched || elapsed < Duration::from_secs(5),
                        "Expected a stable {target:?} viewport, got {actual:?} at scale {scale}"
                    );
                }
                let native = cx.update_window(handle, |_, window, _| native_window(window))??;
                exercise(cx, handle, output).await?;
                Ok(native)
            }
            .await;
            let _ = tx.send(result);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    let native = rx.recv()??;
    ensure!(
        !owns_window(native),
        "GPUI retained the native window after quit"
    );
    Ok(())
}

fn help_views(cx: &mut AsyncApp, handle: AnyWindowHandle, output: Option<PathBuf>) -> Result<()> {
    for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
        cx.update_window(handle, |root, window, cx| -> Result<()> {
            let studio = root.downcast::<Studio>().unwrap();
            studio.update(cx, |s, cx| {
                ui_language::set(index);
                s.map.java_keys = index % 2 == 1;
                s.key(&key("f1"), window, cx);
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let s = studio.read(cx);
            ensure!(s.sidebar == Sidebar::Help && !s.busy);
            for message in [help::GESTURES, help::REPORT_BUG, help::DISCLAIMER] {
                ensure!(
                    (tr(message) == message) == (index == 0),
                    "Missing help text for {}: {message}",
                    lang.code
                );
            }
            ensure!(matches!(s.updates, Updates::Idle));
            let scroll = s.panel_scroll(ScrollPanel::Help);
            let height = scroll.bounds().size.height;
            let extra = scroll.max_offset().y;
            ensure!(
                height > px(450.) && extra < height,
                "Unexpected help layout for {}",
                lang.code
            );
            let frame = window.render_to_image()?;
            ensure!(frame.width() >= 880 && frame.height() >= 680);
            if let Some(dir) = &output {
                frame.save(dir.join(format!("{}.png", lang.code)))?;
            }
            println!("{} visible {height:?}, extra {extra:?}", lang.code);
            studio.update(cx, |s, cx| s.key(&key("escape"), window, cx));
            ensure!(studio.read(cx).sidebar == Sidebar::Main);
            Ok(())
        })??;
    }
    let fixture = tempfile::tempdir()?;
    let dir = fixture.path().join("Windward Isles");
    mca_selector::fixture::generate(&dir, 1, false)?;
    let world = Arc::new(World::open(&dir)?);
    cx.update_window(handle, |root, window, cx| {
        root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
            s.recent.push(crate::recent::Recent {
                path: dir,
                dimension: world.stored_dimension().to_owned(),
                folder: Some(world.root.clone()),
                inputs: crate::input_paths::InputPaths::current(&world),
            });
            s.status = "Ready".into();
            s.map.style.level = 1;
            s.accept_index(world);
            s.act(Action::Fit, window, cx);
            s.act(Action::All, window, cx);
        });
    })?;
    for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
        let locale = lang.code;
        cx.update_window(handle, |root, window, cx| -> Result<()> {
            let studio = root.downcast::<Studio>().unwrap();
            let selected = studio.read(cx).selected.clone();
            studio.update(cx, |s, cx| {
                ui_language::set(index);
                s.updates = Updates::Current;
                s.key(&key("f1"), window, cx);
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let frame = window.render_to_image()?;
            if let Some(dir) = &output {
                frame.save(dir.join(format!("map-{locale}.png")))?;
            }
            let before = studio.read(cx);
            ensure!(before.sidebar == Sidebar::Help && before.count == 1024);
            ensure!(before.bounds.get().size.width == px(880. - panel_width()));
            studio.update(cx, |s, cx| s.key(&key("escape"), window, cx));
            let after = studio.read(cx);
            ensure!(after.sidebar == Sidebar::Main && Arc::ptr_eq(&selected, &after.selected));
            // With one region and 1,024 selected chunks the two panels use
            // different units. Capture the counts after dismissing help.
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            ensure!(studio.read(cx).count == 1024);
            if let Some(dir) = &output {
                window
                    .render_to_image()?
                    .save(dir.join(format!("counts-{locale}.png")))?;
            }
            Ok(())
        })??;
    }
    Ok(())
}

fn tag_views(cx: &mut AsyncApp, handle: AnyWindowHandle, output: Option<PathBuf>) -> Result<()> {
    use mca_selector::tags::Document;
    let fixture = tempfile::tempdir()?;
    let dir = fixture.path().join("Isles");
    mca_selector::fixture::generate(&dir, 1, true)?;
    let world = Arc::new(World::open(&dir)?);
    let mut selection = Selection::default();
    selection.set(0, 0, true);
    let original = Document::open(&world, &selection)?;
    for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
        cx.update_window(handle, |root, window, cx| -> Result<()> {
            let studio = root.downcast::<Studio>().unwrap();
            studio.update(cx, |s, cx| {
                ui_language::set(index);
                s.accept_index(world.clone());
                s.inspector = Some(Editor::new(original.clone()));
                for nav in ["end", "up", "up", "up", "right", "left"] {
                    s.key(&key(nav), window, cx);
                }
                assert_eq!(s.tags.name, "sections");
                s.key(&key("home"), window, cx);
                s.key(&key("down"), window, cx);
                s.key(&key("ctrl-c"), window, cx);
                s.key(&key("ctrl-v"), window, cx);
                s.key(&key("ctrl-v"), window, cx);
                s.tags.index = "time".into();
                for nav in ["ctrl-f", "enter", "f3", "f3"] {
                    s.key(&key(nav), window, cx);
                }
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let state = studio.read(cx);
            ensure!(
                state.tags.name == "InhabitedTime2" && !state.error,
                "{}",
                state.status
            );
            let frame = window.render_to_image()?;
            ensure!(frame.width() >= 880 && frame.height() >= 680);
            if let Some(dir) = &output {
                frame.save(dir.join(format!("{}.png", lang.code)))?;
            }
            studio.update(cx, |s, cx| {
                let raw = s.tags.value.clone();
                s.act(Action::Tag(Tool::Snbt(true)), window, cx);
                assert_eq!(s.tags.value, format!("{raw}L"));
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let frame = window.render_to_image()?;
            if let Some(dir) = &output {
                frame.save(dir.join(format!("snbt-{}.png", lang.code)))?;
            }
            studio.update(cx, |s, cx| {
                s.act(Action::Tag(Tool::Snbt(false)), window, cx);
                assert!(s.tags.value.parse::<i64>().is_ok());
                s.key(&key("ctrl-z"), window, cx);
                s.key(&key("ctrl-z"), window, cx);
            });
            ensure!(!studio.read(cx).inspector.as_ref().unwrap().dirty());
            studio.update(cx, |s, cx| {
                for nav in ["ctrl-n", "up", "tab"] {
                    s.key(&key(nav), window, cx);
                }
                assert_eq!(s.tags.new_name, "Unknown");
                assert_eq!(s.tags.new_value, "0");
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let frame = window.render_to_image()?;
            if let Some(dir) = &output {
                frame.save(dir.join(format!("new-tag-{}.png", lang.code)))?;
            }
            studio.update(cx, |s, cx| {
                s.key(&key("ctrl-enter"), window, cx);
                assert!(s.inspector.as_ref().unwrap().dirty(), "{}", s.status);
                assert_eq!(s.tags.name, "Unknown");
                s.key(&key("ctrl-z"), window, cx);
            });
            ensure!(!studio.read(cx).inspector.as_ref().unwrap().dirty());
            for (name, tool) in [
                ("copy-root", Tool::Layer("region")),
                ("cut-root", Tool::AskCutRoot),
                ("paste-root", Tool::CutRoot),
                ("restored", Tool::PasteRoot),
                ("absent", Tool::Layer("poi")),
                ("created", Tool::CreateRoot),
                ("confirm", Tool::AskRemoveRoot),
            ] {
                studio.update(cx, |s, cx| s.act(Action::Tag(tool), window, cx));
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
                let state = studio.read(cx);
                ensure!(!state.error, "{}: {}", lang.code, state.status);
                ensure!(
                    state.inspector.as_ref().unwrap().dirty()
                        == matches!(name, "paste-root" | "created" | "confirm")
                );
                let frame = window.render_to_image()?;
                if let Some(dir) = &output {
                    frame.save(dir.join(format!("{name}-{}.png", lang.code)))?;
                }
            }
            studio.update(cx, |s, cx| {
                s.key(&key("escape"), window, cx);
                assert!(s.inspector.as_ref().unwrap().dirty());
                s.key(&key("ctrl-z"), window, cx);
                assert!(!s.inspector.as_ref().unwrap().dirty());
                s.key(&key("ctrl-y"), window, cx);
                s.act(Action::Tag(Tool::AskRemoveRoot), window, cx);
                s.act(Action::Tag(Tool::RemoveRoot), window, cx);
            });
            let state = studio.read(cx);
            ensure!(!state.error && !state.inspector.as_ref().unwrap().dirty());
            studio.update(cx, |s, _| {
                s.inspector = Some(Editor::new(original.clone()));
                for part in ["sections", "0", "block_states", "data"] {
                    s.tags.index = part.into();
                    s.tag_action(Tool::Jump);
                    assert!(!s.error, "{}", s.status);
                    s.tag_action(Tool::Child);
                    assert!(!s.error, "{}", s.status);
                }
            });
            let mut previous = None;
            // In both single-field cases the highlighted bits cross a word
            // boundary. The 63-bit case also exercises a 19-digit limit.
            for (name, bits, field) in [("crossing", 5, 12), ("bulk", 5, 12), ("wide", 63, 1)] {
                studio.update(cx, |s, cx| {
                    s.tags.bits = bits.to_string();
                    s.tag_action(Tool::Split(true));
                    s.tags.index = field.to_string();
                    s.tag_action(Tool::Jump);
                    assert!(!s.error && s.tags.value.parse::<u64>().unwrap() < 1u64 << bits);
                    if name == "bulk" {
                        s.key(&key("ctrl-a"), window, cx);
                    }
                });
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
                let state = studio.read(cx);
                ensure!(!state.error && !state.inspector.as_ref().unwrap().dirty());
                let frame = window.render_to_image()?;
                if let Some(last) = &previous {
                    ensure!(last != &frame, "No visible update for {name}");
                }
                if let Some(dir) = &output {
                    frame.save(dir.join(format!("{name}-{}.png", lang.code)))?;
                }
                previous = Some(frame);
            }
            // Scroll the active packed field out of view and back with native
            // GPUI input. A hidden cell must not receive an edit.
            let position = studio
                .read(cx)
                .inspector
                .as_ref()
                .unwrap()
                .table_bounds()
                .center();
            for (lines, expected) in [(-4., ""), (4., "1")] {
                window.dispatch_event(
                    ScrollEvent {
                        position,
                        delta: ScrollDelta::Lines(point(0., lines)),
                        ..Default::default()
                    }
                    .to_platform_input(),
                    cx,
                );
                window.draw(cx).clear(cx);
                let s = studio.read(cx);
                let editor = s.inspector.as_ref().unwrap();
                ensure!(
                    s.tags.index == expected
                        && editor.can_set() != expected.is_empty()
                        && !s.error
                        && !editor.dirty(),
                    "{}: field {} after {lines} lines",
                    lang.code,
                    s.tags.index
                );
                if lines < 0. {
                    ensure!(
                        previous.as_ref() != Some(&window.render_to_image()?),
                        "No scroll in {}",
                        lang.code
                    );
                }
            }
            println!(
                "{} verified scrolling, clipboard, navigation and layer roots",
                lang.code
            );
            Ok(())
        })??;
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_structures_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_STRUCTURE_FRAMES", structure_views)
}

fn structure_views(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    output: Option<PathBuf>,
) -> Result<()> {
    use mca_selector::region::{Writer, encode};
    let fixture = tempfile::tempdir()?;
    let folder = fixture.path().join("Isles");
    let dir = folder.join("region");
    std::fs::create_dir_all(&dir)?;
    let mut writer = Writer::create(&dir.join("r.0.0.mca"))?;
    let start =
        fastnbt::nbt!({"structures":{"starts":{"test":{"id":"test","BB":[I;0,0,0,31,10,15]}}}});
    writer.push(0, 0, &encode(&fastnbt::to_bytes(&start)?)?)?;
    for i in [1, 2] {
        writer.push(i, 0, &mca_selector::fixture::chunk(i as i32, 0, false)?)?;
    }
    writer.finish()?;
    let world = Arc::new(World::open(&folder)?);
    let mut seed = Selection::default();
    seed.set(0, 0, true);
    seed.set(2, 0, true);
    let seed = Arc::new(seed);
    for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
        cx.update_window(handle, |root, window, cx| -> Result<()> {
            let studio = root.downcast::<Studio>().unwrap();
            studio.update(cx, |s, cx| {
                ui_language::set(index);
                s.accept_index(world.clone());
                s.apply(seed.clone());
                s.status = "Ready".into();
                s.map.style.level = 1;
                if !s.filter.options {
                    s.act(Action::FilterOptions, window, cx);
                }
            });
            window.draw(cx).clear(cx);
            studio.update(cx, |s, cx| s.act(Action::Fit, window, cx));
            let scroll = studio.read(cx).panel_scroll(ScrollPanel::Selection);
            scroll.set_offset(point(px(0.), -scroll.max_offset().y));
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let frame = window.render_to_image()?;
            ensure!(frame.width() >= 880 && frame.height() >= 680);
            if let Some(dir) = &output {
                frame.save(dir.join(format!("{}.png", lang.code)))?;
            }
            studio.update(cx, |s, cx| -> Result<()> {
                ensure!(s.count == 2 && s.filter.options);
                // The test owns the event loop during frame readback. Capture only
                // this worker's completion, then feed it to the normal dispatcher.
                let (tx, rx) = async_channel::unbounded();
                let main = std::mem::replace(&mut s.tx, tx);
                s.act(
                    Action::Structures(StructureRule::ExcludePartial),
                    window,
                    cx,
                );
                s.tx = main;
                ensure!(s.busy);
                s.inbox.push_back(rx.recv_blocking()?);
                s.poll(cx);
                ensure!(
                    !s.error && !s.busy && s.count == 1 && s.selected.contains(2, 0),
                    "{}",
                    s.status
                );
                ensure!(s.status == ui_language::selection_message(2, 1));
                s.act(Action::Undo, window, cx);
                ensure!(s.status == ui_language::selection_message(1, 2));
                ensure!(s.count == 2 && *s.selected == *seed);
                s.act(Action::Redo, window, cx);
                ensure!(s.count == 1 && s.selected.contains(2, 0));
                s.act(Action::Undo, window, cx);
                println!("{} filtered and restored a partial structure", lang.code);
                Ok(())
            })
        })??;
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_imports_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_IMPORT_FRAMES", import_views)
}

fn import_views(cx: &mut AsyncApp, handle: AnyWindowHandle, output: Option<PathBuf>) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let folder = temp.path().join("Isles");
    mca_selector::fixture::generate(&folder, 1, false)?;
    let world = Arc::new(World::open(&folder)?);
    let mut selected = Selection::default();
    selected.set(2, 3, true);
    // A one-chunk move crosses the region edge with one of two chunks.
    selected.set(31, 3, true);
    let clip = jobs::Clipboard::copy(world.clone(), &selected)?;
    for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
        cx.update_window(handle, |root, window, cx| -> Result<()> {
            let studio = root.downcast::<Studio>().unwrap();
            studio.update(cx, |s, cx| {
                ui_language::set(index);
                s.accept_index(world.clone());
                s.map.style.level = 1;
                s.apply(Arc::new(selected.clone()));
                s.tools.clipboard = Some(clip.clone());
                s.tools.reset_import();
                s.panel_scroll(ScrollPanel::Tools)
                    .set_offset(point(px(0.), px(-300.)));
                s.begin_placement();
                s.act(Action::Original, window, cx);
            });
            window.draw(cx).clear(cx);
            let scroll = studio.read(cx).panel_scroll(ScrollPanel::Tools).clone();
            ensure!(scroll.offset().y == px(0.));
            let origin = scroll.bounds().bottom();
            let map = studio.read(cx).bounds.get();
            let warning = tools_panel::COMMAND_WARNING;
            ensure!(
                tr("Move preview") != tr("Pan")
                    && [
                        warning,
                        "Move preview",
                        "Wheel to zoom",
                        "Ctrl+V to save   ·   Esc to cancel"
                    ]
                    .iter()
                    .all(|&key| !tr(key).is_empty() && (tr(key) == key) == (index == 0)),
                "{}",
                lang.code
            );
            // Expected empty, occupied and eligible positions after each action.
            for (action, expected, capture) in [
                (Action::Vertical(1), Some((0, 2, 0)), Some("vertical")),
                (Action::Original, Some((0, 2, 0)), None),
                (Action::Move(1, 0), Some((1, 1, 1)), Some("skip")),
                (Action::Overwrite, Some((1, 1, 2)), None),
                (Action::ImportLinks, Some((1, 1, 2)), Some("overwrite")),
                (Action::DistantImportLinks, Some((1, 1, 2)), Some("distant")),
                (Action::LimitPaste, Some((0, 0, 0)), Some("clipped")),
                (Action::LimitPaste, Some((1, 1, 2)), None),
                (Action::Pan, Some((1, 1, 2)), Some("pan")),
                (Action::Box, Some((1, 1, 2)), None),
                (Action::Move(32, 0), Some((2, 0, 2)), Some("empty")),
                (Action::CancelPaste, None, None),
                (Action::DistantCopyLinks, None, Some("copies")),
                (Action::DistantCopyLinks, None, None),
            ] {
                studio.update(cx, |s, cx| {
                    s.act(action, window, cx);
                    if matches!(action, Action::Pan) {
                        s.key(&key("b"), window, cx);
                        s.key(&key("right"), window, cx);
                        assert_eq!(s.tools.offset, Some((2, 0)));
                        s.key(&key("left"), window, cx);
                    }
                });
                window.draw(cx).clear(cx);
                scroll.set_offset(point(px(0.), -scroll.max_offset().y));
                window.draw(cx).clear(cx);
                let s = studio.read(cx);
                ensure!(
                    s.bounds.get() == map && !s.busy,
                    "map moved in {}",
                    lang.code
                );
                let edge = scroll.bounds().bottom();
                if let Some((empty, occupied, eligible)) = expected {
                    ensure!((s.pointer == PointerMode::Pan) == (capture == Some("pan")));
                    let counts = s.placement_counts().unwrap().as_ref().unwrap();
                    ensure!(
                        (counts.empty, counts.occupied) == (empty, occupied),
                        "{}",
                        lang.code
                    );
                    ensure!(
                        counts.affected(s.tools.overwrite) == eligible,
                        "{}",
                        lang.code
                    );
                    ensure!(
                        s.can_import() == (eligible > 0),
                        "unexpected save state {}",
                        lang.code
                    );
                    if capture == Some("overwrite") {
                        ensure!(s.tools.structure_links == Some(LinkScope::Nearby));
                    }
                    if capture == Some("distant") {
                        ensure!(s.tools.structure_links == Some(LinkScope::Dimension));
                        ensure!(s.tools.copy_links == LinkScope::Nearby);
                    }
                    // The pinned command warning uses space for either kind of shift.
                    if s.tools.offset == Some((0, 0)) && s.tools.vertical == 0 {
                        ensure!(edge == origin);
                    } else {
                        ensure!(
                            edge < origin && scroll.bounds().size.height > px(220.),
                            "{}",
                            lang.code
                        );
                    }
                } else {
                    ensure!(s.tools.offset.is_none() && s.tools.structure_links.is_none());
                    ensure!(
                        (s.tools.copy_links == LinkScope::Dimension) == (capture == Some("copies"))
                    );
                    ensure!(edge > origin && !s.can_import() && s.placement_counts().is_none());
                }
                if let (Some(name), Some(dir)) = (capture, &output) {
                    window
                        .render_to_image()?
                        .save(dir.join(format!("{name}-{}.png", lang.code)))?;
                }
            }
            println!("{} placement warning and reset", lang.code);
            Ok(())
        })??;
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_field_scopes_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_FIELD_FRAMES", field_views)
}

fn field_views(cx: &mut AsyncApp, handle: AnyWindowHandle, output: Option<PathBuf>) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let folder = temp.path().join("Isles");
    mca_selector::fixture::generate(&folder, 1, false)?;
    let world = Arc::new(World::open(&folder)?);
    let mut selected = Selection::default();
    selected.set(2, 3, true);
    let selected = Arc::new(selected);
    for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
        cx.update_window(handle, |root, window, cx| -> Result<()> {
            let studio = root.downcast::<Studio>().unwrap();
            studio.update(cx, |s, cx| {
                ui_language::set(index);
                s.accept_index(world.clone());
                s.apply(selected.clone());
                s.map.style.level = 1;
                s.status = "Ready".into();
                if !s.tools_open {
                    s.act(Action::Tools, window, cx);
                }
            });
            window.draw(cx).clear(cx);
            studio.update(cx, |s, cx| s.act(Action::Fit, window, cx));
            let scroll = studio.read(cx).panel_scroll(ScrollPanel::Tools);
            scroll.set_offset(point(px(0.), -scroll.max_offset().y));
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let s = studio.read(cx);
            ensure!(s.tools_open && *s.selected == *selected && !s.busy);
            let frame = window.render_to_image()?;
            ensure!(frame.width() >= 880 && frame.height() >= 680);
            if let Some(dir) = &output {
                frame.save(dir.join(format!("{}.png", lang.code)))?;
            }
            println!("{} field change scopes", lang.code);
            Ok(())
        })??;
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn named_banner_layer_on_the_map() -> Result<()> {
    use mca_selector::region::{Writer, encode};
    compact_async("MCA_SELECTOR_BANNER_FRAMES", async |cx, handle, output| {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("region");
        std::fs::create_dir(&dir)?;
        let region = Region(0, 0);
        let mut writer = Writer::create(&dir.join(region.name()))?;
        let chunk = fastnbt::nbt!({"DataVersion":4325,"xPos":0,"zPos":0,"yPos":-4,
            "Status":"minecraft:full","sections":[{"Y":3i8,
                "block_states":{"palette":[{"Name":"minecraft:sand"}]},
                "biomes":{"palette":["minecraft:plains"]}}],
            "block_entities":[
            {"id":"minecraft:banner","x":2,"y":72,"z":3,"CustomName":{"text":"Hilltop Base"}},
            {"id":"minecraft:banner","x":14,"y":64,"z":15,"CustomName":"East gate"}
        ],"structures":{"starts":{"minecraft:fortress":{"id":"fortress"}}}});
        writer.push(0, 1, &encode(&fastnbt::to_bytes(&chunk)?)?)?;
        writer.finish()?;
        let world = Arc::new(World::open(tmp.path())?);
        let cache = mca_selector::tiles::Tiles::open(
            tmp.path(),
            &tmp.path().join("map.db"),
            Display::default(),
        )?;
        let stamp = cache
            .preview_at(region, None, 1)?
            .0
            .stamp
            .expect("missing terrain stamp");
        let (epoch, before) = cx.update_window(handle, |root, win, cx| -> Result<_> {
            let studio = root.downcast::<Studio>().unwrap();
            studio.update(cx, |s, _| {
                s.accept_index(world);
                s.camera.x = 0.5;
                s.camera.z = 0.5;
                s.camera.scale = 22.;
                s.grid = Grid::both(false);
                s.map.style.show_missing = false;
                s.images.insert(
                    region,
                    jobs::Image {
                        stamp: Some(stamp.clone()),
                        stride: 1,
                        unreadable: None,
                        image: Arc::new(RenderImage::new([image::Frame::new(
                            image::RgbaImage::from_pixel(1, 1, image::Rgba([54, 73, 45, 255])),
                        )])),
                        values: None,
                    },
                );
            });
            win.draw(cx).clear(cx);
            win.draw(cx).clear(cx);
            let before = win.render_to_image()?;
            let epoch = studio.update(cx, |s, _| {
                assert!(s.scanning.is_empty() && !s.markers.contains_key(&region));
                s.control(Control::Banners);
                s.epoch
            });
            Ok((epoch, before))
        })??;
        for structures in [false, true] {
            let start = Instant::now();
            loop {
                let ready = cx.update_window(handle, |root, win, cx| -> Result<_> {
                    let studio = root.downcast::<Studio>().unwrap();
                    win.draw(cx).clear(cx);
                    let s = studio.read(cx);
                    ensure!(!s.error, "{}", s.status);
                    let Some(layers) = s.markers.peek(&region).map(|hit| &hit.layers) else {
                        return Ok(false);
                    };
                    if layers.starts.is_some() != structures {
                        return Ok(false);
                    }
                    ensure!(s.epoch == epoch && s.scanning.is_empty());
                    let near = s.hovered_markers(region, 0, Some((2, 4)));
                    ensure!(near.contains("Hilltop Base  (2, 72, 3)"), "{near}");
                    ensure!(near.contains("fortress") == structures);
                    ensure!(
                        s.hovered_markers(region, 0, Some((15, 15)))
                            .contains("East gate")
                    );
                    Ok(true)
                })??;
                if ready {
                    break;
                }
                ensure!(
                    start.elapsed() < Duration::from_secs(8),
                    "marker worker timeout"
                );
                cx.background_executor()
                    .timer(Duration::from_millis(15))
                    .await;
            }
            cx.update_window(handle, |root, win, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                win.draw(cx).clear(cx);
                let frame = win.render_to_image()?;
                let gold = frame
                    .pixels()
                    .zip(before.pixels())
                    .filter(|(p, old)| p != old && p[0] > 210 && p[1] > 150 && p[2] < 120)
                    .count();
                ensure!(gold > 48, "missing banner label, found {gold} gold pixels");
                if let Some(dir) = &output {
                    frame.save(dir.join(format!("banners-{structures}.png")))?;
                }
                studio.update(cx, |s, cx| {
                    if !structures {
                        s.control(Control::Markers);
                    } else {
                        s.control(Control::Banners);
                        assert_eq!(s.hovered_markers(region, 0, None).trim(), "fortress");
                        s.control(Control::Banners);
                        s.control(Control::Markers);
                        assert!(s.hovered_markers(region, 0, None).contains("Hilltop Base"));
                        assert!(s.scanning.is_empty() && s.epoch == epoch);
                        let same = s.images.remove(&region).unwrap();
                        s.act(Action::Heat(!s.map.active), win, cx);
                        assert_eq!(s.epoch, epoch + 1);
                        assert!(s.images.is_empty());
                        assert!(s.hovered_markers(region, 0, None).is_empty());
                        s.accept_image(region, same);
                        let mut scene = s.scene();
                        let legend = s.marker_layer(&mut scene);
                        assert!(!legend.labels.is_empty());
                        assert!(s.hovered_markers(region, 0, None).contains("Hilltop Base"));
                        assert!(s.scanning.is_empty());
                    }
                });
                Ok(())
            })??;
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_marker_groups_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_MARKER_FRAMES", |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Isles");
        mca_selector::fixture::generate(&folder, 1, false)?;
        let world = Arc::new(World::open(&folder)?);
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                studio.update(cx, |s, cx| {
                    ui_language::set(index);
                    s.accept_index(world.clone());
                    s.map.style.level = 1;
                    s.status = "Ready".into();
                    s.camera.x = 16.;
                    s.camera.z = 16.;
                    s.map.structures = true;
                    s.map.banners = true;
                    s.map.show_groups = false;
                    s.control(Control::AllMarkers);
                    s.act(
                        Action::Map(Control::Section(map_controls::Section::Map)),
                        window,
                        cx,
                    );
                });
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
                let scroll = studio.read(cx).panel_scroll(ScrollPanel::View).clone();
                let collapsed = scroll.max_offset().y;
                ensure!(
                    scroll.max_offset().x == px(0.),
                    "Marker controls overflow in {}",
                    lang.code
                );
                scroll.set_offset(point(px(0.), -collapsed));
                if let Some(dir) = &output {
                    window.draw(cx).clear(cx);
                    window
                        .render_to_image()?
                        .save(dir.join(format!("markers-{}.png", lang.code)))?;
                }
                studio.update(cx, |s, cx| {
                    let epoch = s.epoch;
                    for control in [
                        Control::MarkerGroups,
                        Control::MarkerGroup("abandoned_camp_forest"),
                        Control::MarkerGroup("mansion"),
                    ] {
                        s.act(Action::Map(control), window, cx);
                    }
                    assert_eq!(s.epoch, epoch);
                    assert!(
                        s.map.show_groups && s.map.hidden_groups.hides("abandoned_camp_meadow")
                    );
                    assert!(s.map.hidden_groups.hides("mansion"));
                });
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
                let end = scroll.max_offset();
                ensure!(
                    end.x == px(0.) && end.y >= collapsed + px(26. * 34.),
                    "Group list did not fit {}: {end:?}",
                    lang.code
                );
                let first = -scroll.offset().y;
                ensure!(
                    first > collapsed + px(200.) && first < end.y - px(400.),
                    "First switches outside the panel for {}: {first:?}",
                    lang.code
                );
                for (name, offset) in [("first", first), ("last", end.y)] {
                    scroll.set_offset(point(px(0.), -offset));
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                    ensure!((scroll.offset().y + offset).abs() < px(1.));
                    let frame = window.render_to_image()?;
                    ensure!(frame.width() >= 880 && frame.height() >= 680);
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("{name}-{}.png", lang.code)))?;
                    }
                }
                println!("{} marker groups {first:?} to {end:?}", lang.code);
                Ok(())
            })??;
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_reset_view_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_RESET_FRAMES", reset_views)
}

fn reset_views(cx: &mut AsyncApp, handle: AnyWindowHandle, output: Option<PathBuf>) -> Result<()> {
    use map_controls::{DEFAULT_HEIGHT, Section};
    let temp = tempfile::tempdir()?;
    let folder = temp.path().join("Isles");
    mca_selector::fixture::generate(&folder, 1, false)?;
    let world = Arc::new(World::open(&folder)?);
    let mut selected = Selection::default();
    selected.set(2, 3, true);
    let selected = Arc::new(selected);
    for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
        cx.update_window(handle, |root, window, cx| -> Result<()> {
            let studio = root.downcast::<Studio>().unwrap();
            studio.update(cx, |s, cx| {
                ui_language::set(index);
                s.accept_index(world.clone());
                s.apply(selected.clone());
                if s.recent.is_empty() {
                    s.recent.push(crate::recent::Recent {
                        path: folder.clone(),
                        dimension: world.stored_dimension().to_owned(),
                        folder: Some(world.root.clone()),
                        inputs: crate::input_paths::InputPaths::current(&world),
                    });
                }
                s.camera.x = 17.;
                s.camera.z = 12.;
                s.camera.scale = 1.;
                let page = [Section::Map, Section::Style, Section::Overlay][index % 3];
                s.act(Action::Map(Control::Section(page)), window, cx);
                s.map.active = index % 2 == 0;
                s.map.structures = true;
                s.map.banners = true;
                s.map.hidden.insert("village".into());
                s.map.coordinates = coordinates::Coordinates::Edge;
                s.map.style.smooth = true;
                s.grid = Grid::both(false);
                s.height = -12;
                if !s.map.active {
                    s.display.view = VerticalView::Layer(-12);
                }
                let epoch = s.epoch;
                s.act(Action::Map(Control::ResetView), window, cx);
                assert_eq!(s.epoch, epoch + 1);
                assert_eq!(s.grid, Grid::both(true));
                assert_eq!(s.display, Display::default());
                assert_eq!(s.height, DEFAULT_HEIGHT);
                assert_eq!(s.map.style, map_style::Style::default());
                assert!(
                    !s.map.active && !s.map.structures && !s.map.banners && s.map.hidden.is_empty()
                );
                assert!(s.map.coordinates == coordinates::Coordinates::Off);
                assert_eq!((s.camera.x, s.camera.z, s.camera.scale), (17., 12., 1.));
                assert!(s.map.open && s.map.section == page);
                assert!(Arc::ptr_eq(s.world.as_ref().unwrap(), &world));
                assert_eq!(*s.selected, *selected);
                assert_eq!(s.count, 1);
                s.act(Action::Map(Control::ResetView), window, cx);
                assert_eq!(s.epoch, epoch + 1, "repeated reset discarded current tiles");
            });
            window.draw(cx).clear(cx);
            window.draw(cx).clear(cx);
            let s = studio.read(cx);
            ensure!(!s.busy && !s.error);
            // Both footer actions should fit side by side at the minimum width.
            let visible = s.panel_scroll(ScrollPanel::View).bounds().size.height;
            ensure!(
                visible > px(390.),
                "View footer wrapped for {} ({visible:?})",
                lang.code
            );
            if index > 0 {
                ensure!(tr("Reset view") != "Reset view" && tr(&s.status) != "View reset");
            }
            let frame = window.render_to_image()?;
            ensure!(frame.width() >= 880 && frame.height() >= 680);
            if let Some(dir) = &output {
                frame.save(dir.join(format!("{}.png", lang.code)))?;
            }
            println!("{} reset view {visible:?}", lang.code);
            Ok(())
        })??;
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_dimension_view_in_every_language() -> Result<()> {
    // The worker uses the real settings path. Give the test a private copy
    // of LOCALAPPDATA before starting GPUI or any of its background threads.
    if std::env::var_os("MCA_SELECTOR_VIEW_TEST_CHILD").is_none() {
        let local = tempfile::tempdir()?;
        let status = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "desktop::compact_layout::compact_dimension_view_in_every_language",
                "--ignored",
                "--nocapture",
            ])
            .env("LOCALAPPDATA", local.path())
            .env("MCA_SELECTOR_VIEW_TEST_CHILD", "1")
            .status()?;
        ensure!(status.success() && local.path().join("MCA Selector/settings.sqlite").is_file());
        return Ok(());
    }
    compact_async("MCA_SELECTOR_VIEW_FRAMES", dimension_views)
}

// Saving a view and rendering terrain finish independently. Read the
// one-region fixture only after both the status bar and the map settle.
pub(super) async fn wait_for_single_tile(cx: &mut AsyncApp, handle: AnyWindowHandle) -> Result<()> {
    let start = Instant::now();
    loop {
        let (busy, ready, pending, failed) = cx.update_window(handle, |root, win, cx| {
            win.draw(cx).clear(cx);
            let studio = root.downcast::<Studio>().unwrap();
            let s = studio.read(cx);
            (s.busy, s.ready_tiles, s.pending.len(), s.failed.len())
        })?;
        ensure!(failed == 0, "Failed to render test region");
        if !busy && ready == 1 && pending == 0 {
            return Ok(());
        }
        ensure!(
            start.elapsed().as_secs() < 10,
            "Preview timed out (busy {busy}, ready {ready}, pending {pending})"
        );
        cx.background_executor()
            .timer(Duration::from_millis(10))
            .await;
    }
}

async fn dimension_views(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    output: Option<PathBuf>,
) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let folder = temp.path().join("Isles");
    mca_selector::fixture::generate(&folder, 1, false)?;
    let world = Arc::new(World::open(&folder)?);
    for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
        for save in [true, false] {
            cx.update_window(handle, |root, window, cx| {
                root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                    ui_language::set(index);
                    if save {
                        s.height = 42;
                        s.display.view = VerticalView::Caves(42);
                        s.enter_dimension(Ok(None));
                        s.accept_index(world.clone());
                        s.act(
                            Action::Map(Control::Section(map_controls::Section::World)),
                            window,
                            cx,
                        );
                        s.height = -32 + index as i32;
                        s.display.view = VerticalView::Layer(s.height);
                    }
                    s.act(Action::Map(Control::DimensionView(save)), window, cx);
                    assert!(s.busy);
                });
            })?;
            wait_for_single_tile(cx, handle).await?;
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                window.draw(cx).clear(cx);
                let s = studio.read(cx);
                ensure!(!s.error && s.views.saved == save, "{}", s.status);
                ensure!(s.map.open && s.map.section == map_controls::Section::World);
                if index > 0 {
                    for name in [
                        "Save view",
                        "Forget view",
                        "Dimension view",
                        s.status.as_str(),
                    ] {
                        ensure!(tr(name) != name, "{} missing {name}", lang.code);
                    }
                }
                if save {
                    let frame = window.render_to_image()?;
                    ensure!(frame.width() >= 880 && frame.height() >= 680);
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("{}.png", lang.code)))?;
                    }
                }
                Ok(())
            })??;
            // Read it back through the same job as opening a region folder
            // from Explorer. Make the live height different from either result.
            let region = world.layers.region.clone();
            let opened = cx
                .background_executor()
                .spawn(async move { crate::jobs::open(region, &Default::default()) })
                .await?;
            cx.update_window(handle, |root, _, cx| -> Result<()> {
                root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                    s.height = 77;
                    s.display.view = VerticalView::Below(77);
                    s.inbox.push_back(Message::Job(Ok(opened)));
                    s.poll(cx);
                    ensure!(!s.error && s.views.saved == save, "{}", s.status);
                    let expected = if save {
                        VerticalView::Layer(-32 + index as i32)
                    } else {
                        VerticalView::Caves(42)
                    };
                    ensure!(
                        s.display.view == expected,
                        "{} restored the wrong view",
                        lang.code
                    );
                    Ok(())
                })
            })??;
        }
        println!(
            "{} saved, reopened and forgot the dimension view",
            lang.code
        );
    }
    Ok(())
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_height_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_HEIGHT_FRAMES", |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Isles");
        mca_selector::fixture::generate(&folder, 1, false)?;
        let world = Arc::new(World::open(&folder)?);
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                studio.update(cx, |s, cx| {
                    ui_language::set(index);
                    s.accept_index(world.clone());
                    s.key(&key("ctrl-,"), window, cx);
                    s.key(&key("e"), window, cx);
                    s.act(Action::Edit(Field::Height), window, cx);
                    s.height_picker.text = "-2048".into();
                    s.key(&key("enter"), window, cx);
                });
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
                let s = studio.read(cx);
                ensure!(s.map.open && s.map.section == map_controls::Section::Style);
                ensure!(s.display.view == VerticalView::Below(-2048) && s.editing.is_none());
                let bounds = s.panel_scroll(ScrollPanel::View).bounds();
                let track = s.height_picker.track.get();
                ensure!(
                    track.size.width >= px(150.)
                        && track.left() >= bounds.left()
                        && track.right() <= bounds.right()
                );
                ensure!(track.top() >= bounds.top() && track.bottom() + px(40.) <= bounds.bottom());
                let scroll = s.panel_scroll(ScrollPanel::View).clone();
                ensure!(
                    scroll.max_offset().x == px(0.),
                    "Style controls overflow in {}",
                    lang.code
                );
                let frame = window.render_to_image()?;
                ensure!(frame.width() >= 880 && frame.height() >= 680);
                if let Some(dir) = &output {
                    frame.save(dir.join(format!("{}.png", lang.code)))?;
                    scroll.set_offset(point(px(0.), -scroll.max_offset().y));
                    window.draw(cx).clear(cx);
                    window
                        .render_to_image()?
                        .save(dir.join(format!("colors-{}.png", lang.code)))?;
                }
                Ok(())
            })??;
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_intersection_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_INTERSECT_FRAMES", |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Isles");
        mca_selector::fixture::generate(&folder, 1, false)?;
        let world = Arc::new(World::open(&folder)?);
        let csv = temp.path().join("overlap.csv");
        std::fs::write(&csv, "0;0;1;0\n0;0;2;0\n")?;
        let mut seed = Selection::default();
        seed.set(0, 0, true);
        seed.set(1, 0, true);
        let seed = Arc::new(seed);
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                studio.update(cx, |s, cx| -> Result<()> {
                    ui_language::set(index);
                    s.accept_index(world.clone());
                    s.apply(seed.clone());
                    s.act(Action::Combine(Combine::Intersect), window, cx);
                    ensure!(s.filter.mode == Combine::Intersect);
                    if index != 0 {
                        ensure!(tr("Intersect") != "Intersect");
                    }
                    let result = jobs::read_selection(
                        &csv,
                        s.filter.mode,
                        s.selected.clone(),
                        &Default::default(),
                    );
                    s.inbox.push_back(Message::Job(result));
                    s.poll(cx);
                    ensure!(
                        !s.error && s.count == 1 && s.selected.contains(1, 0),
                        "{}",
                        s.status
                    );
                    s.act(Action::Undo, window, cx);
                    ensure!(s.count == 2 && s.selected == seed);
                    s.act(Action::Redo, window, cx);
                    ensure!(s.count == 1 && s.selected.contains(1, 0));
                    Ok(())
                })?;
                window.draw(cx).clear(cx);
                studio.update(cx, |s, cx| s.act(Action::Fit, window, cx));
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
                let frame = window.render_to_image()?;
                ensure!(frame.width() >= 880 && frame.height() >= 680);
                if let Some(dir) = &output {
                    frame.save(dir.join(format!("{}.png", lang.code)))?;
                }
                Ok(())
            })??;
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_errors_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_ERROR_FRAMES", |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("Isles");
        mca_selector::fixture::generate(&dir, 1, true)?;
        let world = Arc::new(World::open(&dir)?);
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let doc = mca_selector::tags::Document::open(&world, &selection)?;
        for (i, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                for screen in [
                    "map",
                    "overlay",
                    "nbt",
                    "packed",
                    "replacement",
                    "operator",
                    "removal",
                    "condition",
                ] {
                    studio.update(cx, |s, cx| {
                        ui_language::set(i);
                        s.map.style.level = 1;
                        s.accept_index(world.clone());
                        s.camera.fit(&world);
                        // Start each sample with the same empty inputs as a newly opened chunk.
                        s.editing = None;
                        s.tags = Default::default();
                        s.inspector = matches!(screen, "nbt" | "packed" | "removal")
                            .then(|| Editor::new(doc.clone()));
                        if screen == "removal" {
                            s.tag_action(Tool::AskRemoveRoot);
                            s.tag_action(Tool::Close);
                            s.tag_action(Tool::RemoveRoot);
                            assert!(s.error && s.status == "Confirm removal first");
                            assert_eq!(tr(&s.status) == s.status, i == 0);
                            assert!(!s.inspector.as_ref().unwrap().dirty());
                            return;
                        }
                        if screen == "condition" {
                            s.filter.query = "xPos = 0".into();
                            s.rules(rule_builder::Edit::Open);
                            s.rules(rule_builder::Edit::Select(1));
                            assert!(s.error && s.status == "Unknown condition");
                            assert_eq!(tr(&s.status) == s.status, i == 0);
                            assert!(s.builder.is_some());
                            return;
                        }
                        if screen == "overlay" {
                            s.map.high = "?".into();
                            s.control(Control::Apply);
                            assert!(s.error && s.status.starts_with(tr("MAXIMUM")));
                            assert!(s.status.contains(tr("Invalid value")));
                            assert!(s.status.contains("\nInvalid overlay maximum"));
                            s.map.high = s.map.overlay.high.to_string();
                            return;
                        }
                        if screen == "packed" {
                            for part in ["sections", "0", "block_states", "data"] {
                                s.tags.index = part.into();
                                s.tag_action(Tool::Jump);
                                s.tag_action(Tool::Child);
                                assert!(!s.error, "{}", s.status);
                            }
                            s.tags.bits = "5".into();
                            s.tag_action(Tool::Split(true));
                            s.tags.index = "12".into();
                            s.tag_action(Tool::Jump);
                            s.key(&key("ctrl-c"), window, cx);
                            assert!(s.error && s.status.contains(tr("Raw")), "{}", s.status);
                            s.key(&key("shift-down"), window, cx);
                            s.key(&key("delete"), window, cx);
                            assert!(s.error && s.status == "Select a single row for this action");
                            if i != 0 {
                                assert_ne!(tr(&s.status), s.status);
                                assert_ne!(tr("Set selected values"), "Set selected values");
                            }
                            s.tags.value = "32".into();
                            s.edit(Field::Value);
                            s.key(&key("enter"), window, cx);
                            assert!(s.error && s.status.contains("31"), "{}", s.status);
                            assert!(!s.inspector.as_ref().unwrap().dirty());
                            return;
                        }
                        if screen == "operator" {
                            let source = "Circle < 12";
                            s.filter.query = source.into();
                            s.rules(rule_builder::Edit::Open);
                            assert!(
                                s.error && s.status.starts_with(tr("Use one of these operators."))
                            );
                            assert!(
                                s.status
                                    .ends_with("contains  !contains\nCircle does not support <")
                            );
                            assert!(s.builder.is_none());
                            assert_eq!(s.filter.query, source);
                            return;
                        }
                        s.status = if screen == "replacement" {
                            use mca_selector::changes::NumericBlockError;
                            let problem = NumericBlockError::Overlap([
                                "minecraft:oak_planks".into(),
                                "minecraft:planks".into(),
                            ]);
                            let error = anyhow::Error::new(problem).context("Editing chunk -4, 8");
                            error_details::job_error(&error)
                        } else if screen == "map" {
                            "Select exactly two existing chunks to swap".into()
                        } else {
                            format!("NBT / {} / sections[0].Y\nInt", "世界abc".repeat(90))
                        };
                        s.error = true;
                    });
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                    let frame = window.render_to_image()?;
                    // The Details button must leave a visible hit target
                    // beside a long unbroken path, even at minimum size.
                    let (w, h) = frame.dimensions();
                    let fill = frame
                        .rows()
                        .skip((h * 94 / 100) as usize)
                        .flatten()
                        .filter(|pixel| pixel.0[..3] == [0x46, 0x2f, 0x39])
                        .count();
                    ensure!(
                        fill > (w / 4) as usize,
                        "{} {screen} has {fill} button pixels",
                        lang.code
                    );
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("{screen}-{}.png", lang.code)))?;
                    }
                }
                studio.update(cx, |s, _| s.rules(rule_builder::Edit::Cancel));
                Ok(())
            })??;
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_gradient_in_every_language() -> Result<()> {
    use overlay_controls::{FLIP_BUTTON, UPDATE_BUTTON};

    compact_async(
        "MCA_SELECTOR_GRADIENT_FRAMES",
        async |cx, handle, output| {
            let temp = tempfile::tempdir()?;
            std::fs::create_dir(temp.path().join("region"))?;
            let world = Arc::new(World::open(temp.path())?);
            for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
                cx.update_window(handle, |root, win, cx| -> Result<()> {
                    let studio = root.downcast::<Studio>().unwrap();
                    studio.update(cx, |s, cx| {
                        ui_language::set(index);
                        s.accept_index(world.clone());
                        s.map = Settings::default();
                        for control in [
                            Control::Section(map_controls::Section::Overlay),
                            Control::Hues,
                            Control::Remember,
                        ] {
                            s.act(Action::Map(control), win, cx);
                        }
                    });
                    win.draw(cx).clear(cx);
                    let s = studio.read(cx);
                    ensure!(!s.error && s.map.editing_preset(0), "{}", s.status);
                    let scroll = s.panel_scroll(ScrollPanel::View).clone();
                    let panel = scroll.bounds();
                    let visible = |b: Bounds<Pixels>| !b.is_empty() && panel.intersect(&b) == b;
                    ensure!(scroll.max_offset().x == px(0.), "{} overflow", lang.code);
                    for (view, offset, button) in [
                        ("hues", px(100.), &FLIP_BUTTON),
                        ("preset", scroll.max_offset().y, &UPDATE_BUTTON),
                    ] {
                        scroll.set_offset(point(px(0.), -offset));
                        win.draw(cx).clear(cx);
                        button.set(None);
                        win.draw(cx).clear(cx);
                        ensure!(button.get().is_some_and(visible), "{} {view}", lang.code);
                        let frame = win.render_to_image()?;
                        if view == "hues" {
                            let track = studio.read(cx).gradient.track.get();
                            ensure!(
                                visible(track) && track.size.width >= px(150.),
                                "{}",
                                lang.code
                            );
                            // Sample clear of the two default handles at red and blue.
                            let pixel = |p: Pixels| (f32::from(p) * win.scale_factor()) as u32;
                            for (hue, expected) in [
                                (1_f32 / 3., [0, 255, 0]),
                                (0.5, [0, 255, 255]),
                                (5. / 6., [155, 12, 155]), // Dimmed beyond blue
                            ] {
                                let x = track.left() + px(9.) + (track.size.width - px(18.)) * hue;
                                let rgb = frame.get_pixel(pixel(x), pixel(track.center().y)).0;
                                ensure!(
                                    rgb.into_iter()
                                        .zip(expected)
                                        .all(|(v, e)| v.abs_diff(e) < 64),
                                    "{} hue {hue} rendered {rgb:?}",
                                    lang.code
                                );
                            }
                        }
                        if let Some(dir) = &output {
                            frame.save(dir.join(format!("{view}-{}.png", lang.code)))?;
                        }
                    }
                    Ok(())
                })??;
            }
            Ok(())
        },
    )
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_overlay_scale_in_every_language() -> Result<()> {
    compact_async("MCA_SELECTOR_SCALE_FRAMES", async |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Isles");
        mca_selector::fixture::generate(&folder, 1, true)?;
        let world = Arc::new(World::open(&folder)?);
        cx.update_window(handle, |root, win, cx| {
            root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                s.accept_index(world);
                s.camera.x = 16.;
                s.camera.z = 16.;
                s.camera.scale = 18.;
                s.status = "Ready".into();
                s.act(Action::Heat(true), win, cx);
            });
        })?;
        wait_for_single_tile(cx, handle).await?;
        for (index, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, win, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                studio.update(cx, |s, cx| {
                    ui_language::set(index);
                    s.map.open = false;
                    s.hover = Some(MapHover::at((14, 12), (14.5, 12.5)));
                    cx.notify();
                });
                win.draw(cx).clear(cx);
                let scroll = studio.read(cx).panel_scroll(ScrollPanel::Selection).clone();
                scroll.set_offset(point(px(0.), -scroll.max_offset().y));
                win.draw(cx).clear(cx);
                overlay_scale::RAMP.set(None);
                win.draw(cx).clear(cx);
                ensure!(studio.read(cx).overlay_sample(false) == Some(6506));
                let ramp = overlay_scale::RAMP.get().expect("visible activity scale");
                ensure!(
                    ramp.size.width >= px(64.) && scroll.bounds().contains(&ramp.center()),
                    "Scale outside sidebar in {}",
                    lang.code
                );
                let frame = win.render_to_image()?;
                if let Some(dir) = &output {
                    frame.save(dir.join(format!("{}.png", lang.code)))?;
                }
                studio.update(cx, |s, cx| {
                    s.act(
                        Action::Map(Control::Section(map_controls::Section::Overlay)),
                        win,
                        cx,
                    );
                });
                win.draw(cx).clear(cx);
                overlay_scale::RAMP.set(None);
                win.draw(cx).clear(cx);
                ensure!(studio.read(cx).overlay_sample(false) == Some(6506));
                let ramp = overlay_scale::RAMP.get().expect("visible settings scale");
                ensure!(ramp.size.width >= px(64.) && ramp.right() < px(panel_width()));
                let frame = win.render_to_image()?;
                if let Some(dir) = &output {
                    frame.save(dir.join(format!("overlay-{}.png", lang.code)))?;
                }
                Ok(())
            })??;
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_rectangle_filter_in_every_language() -> Result<()> {
    use mca_selector::query::{Query, syntax::FIELDS};
    use rule_builder::{Edit, Pick};
    compact_window("MCA_SELECTOR_RECTANGLE_FRAMES", |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Isles");
        mca_selector::fixture::generate(&folder, 2, false)?;
        let world = Arc::new(World::open(&folder)?);
        let index = FIELDS.iter().position(|f| f.name == "Rectangle").unwrap();
        for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                let source = "xPos = 1";
                studio.update(cx, |s, cx| {
                    ui_language::set(locale);
                    s.accept_index(world.clone());
                    s.filter.query = source.into();
                    s.act(Action::Rules(Edit::Open), window, cx);
                    s.act(Action::Rules(Edit::Pick(Pick::Replace)), window, cx);
                });
                for (view, edit) in [("fields", Edit::Field(index)), ("rectangle", Edit::Use)] {
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                    let frame = window.render_to_image()?;
                    ensure!(frame.width() >= 880 && frame.height() >= 680);
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("{view}-{}.png", lang.code)))?;
                    }
                    ensure!(studio.read(cx).filter.query == source);
                    studio.update(cx, |s, cx| s.act(Action::Rules(edit), window, cx));
                }
                let s = studio.read(cx);
                ensure!(!s.error && s.builder.is_none(), "{}", s.status);
                ensure!(s.filter.query == r#"Rectangle contains "0;0;31;31""#);
                let selected = Query::parse(&s.filter.query)?.run(&world, None)?;
                ensure!(world.count_selected(&selected) == 1024);
                Ok(())
            })??;
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_disjoint_filter_in_every_language() -> Result<()> {
    use mca_selector::query::{Query, syntax::Op};
    use rule_builder::Edit;
    compact_window("MCA_SELECTOR_DISJOINT_FRAMES", |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Isles");
        mca_selector::fixture::generate(&folder, 1, false)?;
        let world = Arc::new(World::open(&folder)?);
        let source = r#"Palette intersects "sand,stone""#;
        for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                studio.update(cx, |s, cx| {
                    ui_language::set(locale);
                    s.accept_index(world.clone());
                    s.filter.query = source.into();
                    s.act(Action::Rules(Edit::Open), window, cx);
                    s.act(Action::Rules(Edit::Compare(Op::Disjoint)), window, cx);
                });
                window.draw(cx).clear(cx);
                window.draw(cx).clear(cx);
                let frame = window.render_to_image()?;
                ensure!(frame.width() >= 880 && frame.height() >= 680);
                if let Some(dir) = &output {
                    frame.save(dir.join(format!("disjoint-{}.png", lang.code)))?;
                }
                ensure!(studio.read(cx).filter.query == source);
                studio.update(cx, |s, cx| s.act(Action::Rules(Edit::Use), window, cx));
                let s = studio.read(cx);
                ensure!(!s.error && s.builder.is_none(), "{}", s.status);
                ensure!(s.filter.query == r#"Palette !intersects "sand,stone""#);
                let selected = Query::parse(&s.filter.query)?.run(&world, None)?;
                ensure!(world.count_selected(&selected) == 768);
                Ok(())
            })??;
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_status_in_every_language() -> Result<()> {
    use mca_selector::query::syntax::STATUS_NAMES;
    use rule_builder::{Edit, Pick};
    use status_picker::Choice;
    compact_window("MCA_SELECTOR_STATUS_FRAMES", |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Isles");
        mca_selector::fixture::generate(&folder, 1, false)?;
        let world = Arc::new(World::open(&folder)?);
        let index = STATUS_NAMES
            .iter()
            .position(|&s| s == "noise_biomes")
            .unwrap();
        for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, window, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                let source = "Status = full";
                studio.update(cx, |s, cx| {
                    ui_language::set(locale);
                    s.accept_index(world.clone());
                    s.filter.query = source.into();
                    s.act(Action::Rules(Edit::Open), window, cx);
                    s.act(Action::Rules(Edit::Status(Choice::Exact)), window, cx);
                    s.act(Action::Rules(Edit::Status(Choice::Namespace)), window, cx);
                    s.act(Action::Rules(Edit::Pick(Pick::Stage)), window, cx);
                });
                for view in ["stages", "exact"] {
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                    let frame = window.render_to_image()?;
                    ensure!(frame.width() >= 880 && frame.height() >= 680);
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("{view}-{}.png", lang.code)))?;
                    }
                    ensure!(studio.read(cx).filter.query == source);
                    if view == "stages" {
                        studio.update(cx, |s, cx| {
                            s.key(&key("escape"), window, cx);
                            s.act(Action::Rules(Edit::Pick(Pick::Stage)), window, cx);
                            s.act(
                                Action::Rules(Edit::Status(Choice::Stage(index))),
                                window,
                                cx,
                            );
                        });
                    }
                }
                studio.update(cx, |s, cx| s.act(Action::Rules(Edit::Use), window, cx));
                let s = studio.read(cx);
                ensure!(!s.error && s.builder.is_none(), "{}", s.status);
                ensure!(s.filter.query == r#"Status = "'minecraft:noise_biomes'""#);
                Ok(())
            })??;
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn compact_change_status_in_every_language() -> Result<()> {
    use field_editor::Edit;
    use mca_selector::{
        operations::{Changes, Edit as Operation, apply},
        query::syntax::STATUS_NAMES,
        region::{Writer, encode},
        tags::Document,
    };
    use status_picker::Choice;
    compact_async("MCA_SELECTOR_CHANGE_FRAMES", async |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Isles");
        std::fs::create_dir_all(folder.join("region"))?;
        // A bare string on a modern chunk must remain bare with Use current.
        let source = fastnbt::nbt!({
            "DataVersion":5141,"xPos":0,"zPos":0,"yPos":-4,
            "status":"full","Status":"mod:unrelated",
            "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:stone"}]}}]
        });
        let path = folder.join("region/r.0.0.mca");
        let mut file = Writer::create(&path)?;
        file.push(0, 1234, &encode(&fastnbt::to_bytes(&source)?)?)?;
        file.finish()?;
        let before = std::fs::read(&path)?;
        let world = Arc::new(World::open(&folder)?);
        let mut one = Selection::default();
        one.set(0, 0, true);
        let initial = "Status=empty";
        cx.update_window(handle, |root, win, cx| {
            root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                s.accept_index(world.clone());
                s.change(one.clone());
                s.act(Action::Tools, win, cx);
                s.tools.fields = initial.into();
                s.act(Action::Fields(Edit::Open), win, cx);
            });
        })?;
        let start = Instant::now();
        loop {
            let ready = cx.update_window(handle, |root, win, cx| {
                win.draw(cx).clear(cx);
                let studio = root.downcast::<Studio>().unwrap();
                let s = studio.read(cx);
                s.current_value("Status") == Some("full") && s.ready_tiles > 0
            })?;
            if ready {
                break;
            }
            ensure!(
                start.elapsed().as_secs() < 10,
                "Status preview did not arrive"
            );
            cx.background_executor()
                .timer(Duration::from_millis(10))
                .await;
        }
        let i = STATUS_NAMES
            .iter()
            .position(|&v| v == "noise_biomes")
            .unwrap();
        for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
            cx.update_window(handle, |root, win, cx| -> Result<()> {
                let studio = root.downcast::<Studio>().unwrap();
                studio.update(cx, |s, cx| {
                    ui_language::set(locale);
                    s.act(Action::Fields(Edit::UseCurrent), win, cx);
                    s.act(Action::Fields(Edit::ChooseStatus), win, cx);
                });
                for view in ["stages", "change"] {
                    win.draw(cx).clear(cx);
                    win.draw(cx).clear(cx);
                    let frame = win.render_to_image()?;
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("{view}-{}.png", lang.code)))?;
                    }
                    let s = studio.read(cx);
                    ensure!(!s.error && s.tools.fields == initial, "{}", s.status);
                    if view == "stages" {
                        ensure!(s.changes.as_ref().unwrap().value() == "'full'");
                        studio.update(cx, |s, cx| {
                            s.key(&key("escape"), win, cx);
                            for edit in [
                                Edit::ChooseStatus,
                                Edit::Status(Choice::Stage(i)),
                                Edit::Status(Choice::Namespace),
                            ] {
                                s.act(Action::Fields(edit), win, cx);
                            }
                        });
                    } else {
                        ensure!(s.changes.as_ref().unwrap().value() == "'minecraft:noise_biomes'");
                    }
                }
                studio.update(cx, |s, cx| {
                    s.key(&key("escape"), win, cx);
                    s.act(Action::Fields(Edit::Open), win, cx);
                });
                ensure!(studio.read(cx).changes.as_ref().unwrap().value() == "empty");
                Ok(())
            })??;
        }
        let command = cx.update_window(handle, |root, win, cx| {
            root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                s.act(Action::Fields(Edit::UseCurrent), win, cx);
                s.act(Action::Fields(Edit::Use), win, cx);
                s.tools.fields.clone()
            })
        })?;
        ensure!(command == "Status='full'");
        let copy = temp.path().join("Edited");
        apply(
            &world,
            &one,
            Operation::Change(&Changes::parse(&command, false)?),
            &copy,
        )?;
        let doc = Document::open(&World::open(&copy)?, &one)?;
        ensure!(doc.get("region", &[])?.as_ref() == &source);
        ensure!(std::fs::read(path)? == before);
        Ok(())
    })
}
