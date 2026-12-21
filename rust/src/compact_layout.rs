//! Keep the compact layout usable across locales without grabbing the
//! desktop or requiring access to any Minecraft saves.
use super::{help::Updates, *};
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};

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
fn compact_tags_in_every_language() -> Result<()> {
    compact_window("MCA_SELECTOR_TAG_FRAMES", tag_views)
}

fn compact_window(
    env: &str,
    exercise: fn(&mut AsyncApp, AnyWindowHandle, Option<PathBuf>) -> Result<()>,
) -> Result<()> {
    let output = std::env::var_os(env).map(PathBuf::from);
    if let Some(dir) = &output {
        std::fs::create_dir(dir)?;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    gpui_platform::application().run(move |cx| {
        let task = cx.open_window(
            WindowOptions {
                show: false,
                focus: false,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(980.), px(700.)),
                    cx,
                ))),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Studio::empty(None, window, cx)),
        );
        cx.spawn(async move |cx| {
            let result: Result<()> = async {
                let handle = task.await?.into();
                let size = size(px(880.), px(680.));
                cx.update_window(handle, |_, window, _| window.resize(size))?;
                let timeout = Instant::now();
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                    if cx.update_window(handle, |_, window, _| window.viewport_size() == size)? {
                        break;
                    }
                    ensure!(timeout.elapsed().as_secs() < 5, "Window resize timed out");
                }
                exercise(cx, handle, output)
            }
            .await;
            let _ = tx.send(result);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    rx.recv()?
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
                dimension: world.dimensions[world.dimension].0.clone(),
                inputs: crate::input_paths::InputPaths::current(&world),
            });
            s.status = "Ready".into();
            s.map.style.level = 1;
            s.accept_index(world);
            s.act(Action::Fit, window, cx);
            s.act(Action::All, window, cx);
        });
    })?;
    for locale in [
        "en_GB", "de_DE", "fr_FR", "ru_RU", "pt_BR", "uk_UA", "ja_JP",
    ] {
        let index = crate::language::index(locale)?;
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
            Ok(())
        })??;
    }
    Ok(())
}

fn tag_views(cx: &mut AsyncApp, handle: AnyWindowHandle, output: Option<PathBuf>) -> Result<()> {
    use mca_selector::tags::Document;
    let fixture = tempfile::tempdir()?;
    let dir = fixture.path().join("Isles");
    mca_selector::fixture::generate(&dir, 1, false)?;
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
                s.act(Action::Tag(Tool::Row(1)), window, cx);
                s.key(&key("ctrl-c"), window, cx);
                s.key(&key("ctrl-v"), window, cx);
                s.key(&key("ctrl-v"), window, cx);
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
                s.key(&key("ctrl-z"), window, cx);
                s.key(&key("ctrl-z"), window, cx);
            });
            ensure!(!studio.read(cx).inspector.as_ref().unwrap().dirty());
            println!("{} pasted and undid two entries", lang.code);
            Ok(())
        })??;
    }
    Ok(())
}
