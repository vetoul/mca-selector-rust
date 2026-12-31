//! Exercise the desktop scheduler and renderer on a real, invisible Windows
//! swap chain. See the benchmark guide for fixture and cache setup.
use super::*;
use anyhow::{Result, ensure};
use mca_selector::overlay::{Metric, Overlay};
use std::time::{Duration, Instant};

#[test]
#[ignore = "Requires a large generated terrain fixture and a Windows GPU"]
fn fit_activity_overview() -> Result<()> {
    measure(Exercise::Overview)
}

#[test]
#[ignore = "Requires a large generated terrain fixture and a Windows GPU"]
fn zoom_during_activity() -> Result<()> {
    measure(Exercise::Zoom {
        check_frames: false,
    })
}

#[test]
#[ignore = "Requires a large generated terrain fixture and a Windows GPU"]
fn zoom_and_verify_activity_frames() -> Result<()> {
    measure(Exercise::Zoom { check_frames: true })
}

#[test]
#[ignore = "Requires a generated --side 12 --terrain world and a Windows GPU"]
fn pan_back_and_forth() -> Result<()> {
    measure(Exercise::Pan)
}

#[test]
#[ignore = "Requires a generated --side 12 --terrain world and a Windows GPU"]
fn pan_and_pinch_on_the_map() -> Result<()> {
    measure(Exercise::Gestures)
}

#[test]
#[ignore = "Requires a generated --side 12 --terrain world and a Windows GPU"]
fn change_activity_range() -> Result<()> {
    measure(Exercise::Range(Metric::InhabitedTime))
}

#[test]
#[ignore = "Requires a generated --side 12 --terrain world and a Windows GPU"]
fn change_path_range() -> Result<()> {
    measure(Exercise::Range(Metric::Path))
}

#[test]
#[ignore = "Requires a generated --side 12 --terrain world and a Windows GPU"]
fn change_block_range() -> Result<()> {
    measure(Exercise::Range(Metric::Blocks))
}

#[test]
#[ignore = "Requires a generated --side 12 --terrain world and a Windows GPU"]
fn redraw_height_views() -> Result<()> {
    measure(Exercise::Height)
}

#[test]
#[ignore = "Requires a generated 12 or 64 region side fixture and a Windows GPU"]
fn search_generation_status() -> Result<()> {
    measure(Exercise::Search(Search::Status))
}

#[test]
#[ignore = "Requires a generated 12 or 64 region side fixture and a Windows GPU"]
fn search_combined_filters() -> Result<()> {
    measure(Exercise::Search(Search::Combined))
}

#[test]
#[ignore = "Requires a generated 12 or 64 region side fixture and a Windows GPU"]
fn search_stored_coordinates() -> Result<()> {
    measure(Exercise::Search(Search::Coordinates))
}

#[test]
#[ignore = "Requires a generated 12 or 64 region side fixture and a Windows GPU"]
fn search_radius() -> Result<()> {
    measure(Exercise::Search(Search::Radius))
}

#[test]
#[ignore = "Requires a generated 12 or 64 region side fixture and a Windows GPU"]
fn search_radius_one() -> Result<()> {
    measure(Exercise::Search(Search::Neighbors))
}

#[derive(Clone, Copy)]
enum Search {
    Combined,
    Coordinates,
    Neighbors,
    Radius,
    Status,
}

enum Exercise {
    Overview,
    Search(Search),
    Zoom { check_frames: bool },
    Pan,
    Gestures,
    Range(Metric),
    Height,
}

fn measure(exercise: Exercise) -> Result<()> {
    let path = std::env::var("MCA_SELECTOR_BENCH_WORLD")?;
    let world = Arc::new(World::open(std::path::Path::new(&path))?);
    if matches!(exercise, Exercise::Search(_)) {
        ensure!(
            matches!(world.regions.len(), 144 | 4096),
            "Use a 12 or 64 region side fixture"
        );
    } else if !matches!(exercise, Exercise::Zoom { .. } | Exercise::Overview) {
        ensure!(world.regions.len() == 144, "Use a 12 × 12 region fixture");
    } else {
        ensure!(
            matches!(world.regions.len(), 2116 | 4096),
            "Use a generated world with 46 or 64 regions per side"
        );
    }
    let (tx, rx) = std::sync::mpsc::channel();
    gpui_platform::application().run(move |cx| {
        let task = cx.open_window(
            WindowOptions {
                show: false,
                focus: false,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1200.), px(800.)),
                    cx,
                ))),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Studio::empty(None, window, cx)),
        );
        cx.spawn(async move |cx| {
            let result: Result<()> = async {
                let handle = task.await?.into();
                cx.update_window(handle, |_, window, _| {
                    window.resize(size(px(1280.), px(820.)))
                })?;
                let timeout = Instant::now();
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(10))
                        .await;
                    if cx.update_window(handle, |_, window, _| {
                        window.viewport_size().width >= px(1250.)
                    })? {
                        break;
                    }
                    ensure!(timeout.elapsed().as_secs() < 5, "Window resize timed out");
                }
                // Wake on GPUI notifications, avoiding OS timer granularity
                // in the measured interval. A missed update fails the test.
                let (notify, changes) = async_channel::bounded(1);
                let timeout = notify.clone();
                let delay = cx.background_executor().timer(Duration::from_secs(90));
                let _deadline = cx.background_executor().spawn(async move {
                    delay.await;
                    timeout.close();
                });
                let _watch = cx.update_window(handle, |root, _, cx| {
                    cx.observe(&root.downcast::<Studio>().unwrap(), move |_, _| {
                        let _ = notify.try_send(());
                    })
                })?;
                let check_frames = match exercise {
                    Exercise::Search(search) => {
                        return filter_searches(cx, handle, world, &changes, search).await;
                    }
                    Exercise::Overview => return fit_overview(cx, handle, world, &changes).await,
                    Exercise::Pan => return pan_views(cx, handle, world, &changes).await,
                    Exercise::Gestures => return gesture_views(cx, handle, world, &changes).await,
                    Exercise::Range(metric) => return change_ranges(cx, handle, world, &changes, metric).await,
                    Exercise::Height => return height_views(cx, handle, world, &changes).await,
                    Exercise::Zoom { check_frames } => check_frames,
                };
                let mut times = Vec::new();
                let mut previous = Vec::<std::sync::Weak<RenderImage>>::new();
                let mut checksum = None;
                let rounds = if check_frames { 64 } else { 9 };
                for run in 0..rounds {
                    let queued = cx.update_window(handle, |root, window, cx| {
                        let studio = root.downcast::<Studio>().unwrap();
                        window.draw(cx).clear(cx);
                        studio.update(cx, |s, cx| {
                            if run == 0 {
                                s.accept_index(world.clone());
                            }
                            s.reset_tiles();
                            s.act(Action::Fit, window, cx);
                            s.act(Action::Heat(true), window, cx);
                        });
                        window.draw(cx).clear(cx);
                        studio.read(cx).pending.len()
                    })?;
                    ensure!(
                        queued == rayon::current_num_threads().min(3),
                        "Expected one initial overlay tile per worker, got {queued}"
                    );
                    cx.background_executor()
                        .timer(Duration::from_millis(20))
                        .await;
                    let start = Instant::now();
                    cx.update_window(handle, |root, window, cx| {
                        root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                            s.act(Action::Map(Control::ResetZoom), window, cx)
                        });
                    })?;
                    let mut visible = None;
                    let ready = loop {
                        let (pending, ready, failed, batches) =
                            cx.update_window(handle, |root, window, cx| {
                                window.draw(cx).clear(cx);
                                let studio = root.downcast::<Studio>().unwrap();
                                let s = studio.read(cx);
                                (s.pending.len(), s.ready_tiles, s.failed.len(), s.batches)
                            })?;
                        ensure!(failed == 0, "Failed tiles after zoom");
                        if ready == 4 {
                            visible.get_or_insert_with(|| start.elapsed());
                        }
                        if pending == 0 {
                            ensure!(
                                batches == 0 && ready == 4,
                                "Expected four detail tiles and no active jobs, got {ready} and {batches}"
                            );
                            break ready;
                        }
                        ensure!(changes.recv().await.is_ok(), "Terrain did not settle");
                    };
                    let elapsed = start.elapsed().as_secs_f64() * 1000.;
                    let visible_ms = visible.unwrap().as_secs_f64() * 1000.;
                    println!("run {run} queued={queued} ready={ready} latency_ms={elapsed:.2}");
                    println!("Visible {run} ms={visible_ms:.2}");
                    if check_frames {
                        // Draw alone can queue texture uploads without submitting
                        // a frame on a hidden window. Read it back after timing.
                        let hash = cx.update_window(handle, |root, win, cx| {
                            let studio = root.downcast::<Studio>().unwrap();
                            let s = studio.read(cx);
                            let frame = win.render_to_image()?;
                            ensure!(
                                previous.iter().all(|image| image.strong_count() == 0),
                                "Previous detail images still live after zoom {run}"
                            );
                            ensure!(
                                s.retained_pixels() == 4 * 512 * 512,
                                "Unexpected retained tiles"
                            );
                            previous.clear();
                            for tile in s.images.values() {
                                previous.push(Arc::downgrade(&tile.image));
                            }
                            s.map_checksum(win, &frame)
                        })??;
                        ensure!(*checksum.get_or_insert(hash) == hash, "Map changed at zoom {run}");
                    }
                    if run >= 2 {
                        times.push(elapsed);
                    }
                }
                if let Some(hash) = checksum {
                    println!("Verified {rounds} rendered maps with checksum {hash}");
                }
                times.sort_by(f64::total_cmp);
                println!("Median {:.2} ms", times[times.len() / 2]);
                Ok(())
            }
            .await;
            let _ = tx.send(result);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    rx.recv()?
}

// Measure the first drawn activity tile separately from the complete map.
// Read back the final image outside both timed intervals.
async fn fit_overview(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    world: Arc<World>,
    changes: &async_channel::Receiver<()>,
) -> Result<()> {
    let expected = world.regions.len();
    let start = cx.update_window(handle, |root, win, cx| {
        let studio = root.downcast::<Studio>().unwrap();
        win.draw(cx).clear(cx);
        studio.update(cx, |s, cx| {
            s.accept_index(world);
            let start = Instant::now();
            s.act(Action::Fit, win, cx);
            s.act(Action::Heat(true), win, cx);
            start
        })
    })?;
    let mut first = None;
    let elapsed = loop {
        let (ready, pending, batches, failed) = cx.update_window(handle, |root, win, cx| {
            win.draw(cx).clear(cx);
            let studio = root.downcast::<Studio>().unwrap();
            let s = studio.read(cx);
            (s.ready_tiles, s.pending.len(), s.batches, s.failed.len())
        })?;
        ensure!(
            failed == 0 && ready <= expected,
            "Unexpected overview tiles"
        );
        if ready > 0 {
            first.get_or_insert_with(|| start.elapsed());
        }
        if pending == 0 {
            ensure!(
                ready == expected && batches == 0,
                "Incomplete overview ({ready}/{expected})"
            );
            break start.elapsed();
        }
        ensure!(changes.recv().await.is_ok(), "Overview did not settle");
    };
    let hash = cx.update_window(handle, |root, win, cx| -> Result<u32> {
        let studio = root.downcast::<Studio>().unwrap();
        let s = studio.read(cx);
        ensure!(s.map.active && s.images.len() == expected);
        ensure!(
            s.images
                .values()
                .all(|img| img.values.is_some() && img.unreadable.is_none())
        );
        s.map_checksum(win, &win.render_to_image()?)
    })??;
    println!(
        "activity regions={expected} first_ms={:.2} complete_ms={:.2} checksum={hash}",
        first.unwrap().as_secs_f64() * 1000.,
        elapsed.as_secs_f64() * 1000.
    );
    Ok(())
}

async fn pan_views(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    world: Arc<World>,
    changes: &async_channel::Receiver<()>,
) -> Result<()> {
    let mib = std::env::var("MCA_SELECTOR_TILE_MIB")
        .unwrap_or_else(|_| "64".into())
        .parse::<usize>()?;
    let budget = preview::Budget::ALL
        .into_iter()
        .find(|v| *v as usize == mib)
        .ok_or_else(|| anyhow::anyhow!("Use 32, 64, 128 or 256 MiB"))?;
    cx.update_window(handle, |root, _, cx| {
        root.downcast::<Studio>().unwrap().update(cx, |s, _| {
            s.control(Control::Budget(budget));
            s.accept_index(world);
            s.status = "Ready".into();
            s.camera.scale = 6.;
        });
    })?;
    let mut steps = Vec::new();
    let mut hashes = Vec::new();
    let mut timings = Vec::new();
    for run in 0..8 {
        let mut total = Duration::ZERO;
        let mut missing = 0;
        let mut peak = 0;
        for (step, x) in (-3..=3).chain((-3..3).rev()).enumerate() {
            let start = Instant::now();
            cx.update_window(handle, |root, _, cx| {
                root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                    s.camera.x = f64::from(32 * x);
                    cx.notify();
                });
            })?;
            let (missing_here, retained) = wait_for_tiles(cx, handle, changes, 24).await?;
            missing += missing_here;
            peak = peak.max(retained);
            let elapsed = start.elapsed();
            total += elapsed;
            if run == 0 {
                timings.push(elapsed.as_micros());
            }
            // Compare every displayed map pixel after timing each step.
            let hash = cx.update_window(handle, |root, win, cx| {
                let frame = win.render_to_image()?;
                root.downcast::<Studio>()
                    .unwrap()
                    .read(cx)
                    .map_checksum(win, &frame)
            })??;
            if run == 0 {
                hashes.push(hash);
            } else {
                ensure!(hashes[step] == hash, "Frame changed at step {step}");
            }
        }
        ensure!(
            peak <= budget.pixels(),
            "Retained preview pixels exceeded {mib} MiB"
        );
        if run > 0 && mib >= 48 {
            ensure!(missing == 0, "Reloaded {missing} tiles on a warm pan");
        }
        let ms = total.as_secs_f64() * 1000.;
        println!("pass {run} missing={missing} peak_pixels={peak} ms={ms:.3}");
        if run != 0 {
            steps.push(ms);
        }
    }
    ensure!(
        hashes.iter().eq(hashes.iter().rev()),
        "Return trip produced different pixels"
    );
    ensure!(hashes[0] != hashes[1], "Use a fixture with --terrain");
    steps.sort_by(f64::total_cmp);
    println!("First trip by stop (µs) {timings:?}");
    println!("Frames {hashes:?}");
    println!("Median {:.3} ms", steps[steps.len() / 2]);
    Ok(())
}

// Dispatch through the map's hitbox on a real swap chain. The platform
// delivers relative pinch factors. A pan and a pinch must both be reversible.
async fn gesture_views(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    world: Arc<World>,
    changes: &async_channel::Receiver<()>,
) -> Result<()> {
    let position = cx.update_window(handle, |root, win, cx| {
        let studio = root.downcast::<Studio>().unwrap();
        studio.update(cx, |s, _| {
            s.accept_index(world.clone());
            s.camera.x = 0.;
            s.camera.z = 0.;
            s.camera.scale = 6.;
        });
        win.draw(cx).clear(cx);
        studio.read(cx).bounds.get().center() + point(px(36.), px(-24.))
    })?;
    let pan = |sign: f32| {
        ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(sign * 192.), px(sign * -96.))),
            ..Default::default()
        }
        .to_platform_input()
    };
    let pinch = |delta| {
        PinchEvent {
            position,
            delta,
            phase: TouchPhase::Moved,
            ..Default::default()
        }
        .to_platform_input()
    };
    let start = MouseMoveEvent {
        position,
        ..Default::default()
    }
    .to_platform_input();
    // Repeat the same pan with Ctrl+left, ending at the same hover point.
    // No move between down and up, and Ctrl is released before the button.
    let drag = |sign: f32| {
        vec![
            MouseDownEvent {
                position: position - point(px(sign * 192.), px(sign * -96.)),
                button: MouseButton::Left,
                modifiers: Modifiers {
                    control: true,
                    ..Default::default()
                },
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
            MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
        ]
    };
    let mut frames = Vec::new();
    for (events, scale, x, z) in [
        (vec![start], 6., 0., 0.),
        (vec![pan(1.)], 6., -32., 16.),
        (vec![pinch(1.)], 12., -29., 14.),
        (vec![pinch(-0.5)], 6., -32., 16.),
        (vec![pan(-1.)], 6., 0., 0.),
        (drag(1.), 6., -32., 16.),
        (drag(-1.), 6., 0., 0.),
    ] {
        let expected = cx.update_window(handle, |root, win, cx| {
            for event in events {
                win.dispatch_event(event, cx);
            }
            root.downcast::<Studio>()
                .unwrap()
                .update(cx, |s, _| s.visible.get(s.camera, &world).len())
        })?;
        wait_for_tiles(cx, handle, changes, expected).await?;
        let hash = cx.update_window(handle, |root, win, cx| {
            let image = win.render_to_image()?;
            let studio = root.downcast::<Studio>().unwrap();
            let s = studio.read(cx);
            let c = s.camera;
            ensure!(
                (c.scale - scale).abs() < 1e-6 && (c.x - x).abs() < 1e-6 && (c.z - z).abs() < 1e-6,
                "Expected ({x}, {z}) at {scale}, got ({}, {}) at {}",
                c.x,
                c.z,
                c.scale
            );
            ensure!(
                s.count == 0 && s.undo.is_empty(),
                "Gesture changed the selection"
            );
            s.map_checksum(win, &image)
        })??;
        frames.push(hash);
    }
    ensure!(
        frames[0] == frames[4] && frames[1] == frames[3],
        "Return frames changed: {frames:?}"
    );
    ensure!(
        frames[0] != frames[1] && frames[1] != frames[2],
        "Expected visible motion: {frames:?}"
    );
    ensure!(
        frames[1] == frames[5] && frames[0] == frames[6],
        "Ctrl+drag and touchpad frames differ: {frames:?}"
    );
    println!("Verified pan, pinch and Ctrl+drag frames {frames:?}");
    cx.update_window(handle, |root, win, cx| {
        let studio = root.downcast::<Studio>().unwrap();
        check_drag_frames(studio, win, cx, position)
    })??;
    cx.update_window(handle, |root, win, cx| -> Result<()> {
        let studio = root.downcast::<Studio>().unwrap();
        let level = studio.update(cx, |s, _| {
            s.map.java_keys = true;
            s.camera.x = 0.5;
            s.camera.z = 0.5;
            s.camera.scale = 2.;
            std::mem::replace(&mut s.map.style.level, 1)
        });
        win.draw(cx).clear(cx);
        win.dispatch_event(
            MouseMoveEvent {
                position,
                ..Default::default()
            }
            .to_platform_input(),
            cx,
        );
        for key in ["+", "ctrl-0"] {
            let event = KeyDownEvent {
                keystroke: Keystroke::parse(key).unwrap(),
                is_held: false,
                prefer_character_input: false,
            };
            win.dispatch_event(event.to_platform_input(), cx);
            win.draw(cx).clear(cx);
            let s = studio.read(cx);
            let c = s.camera;
            let hover = s.hover.map(|h| h.chunk);
            if key == "+" {
                ensure!(
                    c.scale == 2.1 && hover == Some((17, -11)),
                    "Keyboard zoom scale={} hover={hover:?}",
                    c.scale
                );
            } else {
                ensure!(
                    (c.x, c.z, c.scale) == (17.5, -10.5, 16.),
                    "Reset at {}, {} scale={}",
                    c.x,
                    c.z,
                    c.scale
                );
            }
        }
        studio.update(cx, |s, _| s.map.style.level = level);
        println!("Verified Java keyboard zoom and reset on the hovered chunk");
        Ok(())
    })??;
    // A coordinate jump from the overview must stay there until the user
    // requests detail. Use the real scheduler for the transition back to
    // terrain, including the first tile request after overview cancellation.
    let (expected, overview) = cx.update_window(handle, |root, win, cx| -> Result<_> {
        let studio = root.downcast::<Studio>().unwrap();
        studio.update(cx, |s, cx| {
            s.reset_tiles();
            s.camera.scale = 0.01;
            s.map.jump = "r -4 3".into();
            s.act(Action::Map(Control::Go { zoom_in: false }), win, cx);
        });
        win.draw(cx).clear(cx);
        let s = studio.read(cx);
        ensure!((s.camera.x, s.camera.z, s.camera.scale) == (-112., 112., 0.01));
        ensure!(s.pending.is_empty() && s.batches == 0);
        let overview = s.map_checksum(win, &win.render_to_image()?)?;
        let expected = studio.update(cx, |s, cx| {
            s.act(Action::Map(Control::Go { zoom_in: true }), win, cx);
            s.visible.get(s.camera, &world).len()
        });
        ensure!(expected > 0);
        Ok((expected, overview))
    })??;
    wait_for_tiles(cx, handle, changes, expected).await?;
    cx.update_window(handle, |root, win, cx| -> Result<()> {
        let studio = root.downcast::<Studio>().unwrap();
        let s = studio.read(cx);
        ensure!((s.camera.x, s.camera.z, s.camera.scale) == (-112., 112., 16.));
        ensure!(s.count == 0 && s.undo.is_empty() && s.redo.len() == 1);
        let detail = s.map_checksum(win, &win.render_to_image()?)?;
        ensure!(overview != detail, "Missing terrain after coordinate jump");
        println!("Verified coordinate jump overview={overview} detail={detail} tiles={expected}");
        Ok(())
    })??;
    Ok(())
}

fn check_drag_frames(
    studio: Entity<Studio>,
    win: &mut Window,
    cx: &mut App,
    position: Point<Pixels>,
) -> Result<()> {
    use MouseButton::{Left, Middle};
    // Start at the center of a chunk. Keep the hover position identical
    // when comparing the initial frame with the frame after undo.
    let a = position + point(px(3.), px(3.));
    let b = a + point(px(24.), px(12.));
    let motion = |position, pressed_button| {
        MouseMoveEvent {
            position,
            pressed_button,
            ..Default::default()
        }
        .to_platform_input()
    };
    let press = |button| {
        MouseDownEvent {
            position: a,
            button,
            click_count: 1,
            ..Default::default()
        }
        .to_platform_input()
    };
    let release = |position, button| {
        MouseUpEvent {
            position,
            button,
            click_count: 1,
            ..Default::default()
        }
        .to_platform_input()
    };
    let mut frame = |event, count, history| -> Result<u32> {
        win.dispatch_event(event, cx);
        win.draw(cx).clear(cx);
        let s = studio.read(cx);
        ensure!(
            s.count == count && s.undo.len() == history,
            "Drag selected {} chunks with {} undo steps, expected {count} and {history}",
            s.count,
            s.undo.len()
        );
        s.map_checksum(win, &win.render_to_image()?)
    };
    let empty = frame(motion(a, None), 0, 0)?;
    let start = frame(press(Left), 0, 0)?;
    ensure!(start != empty, "Missing rectangle preview");
    ensure!(frame(press(Middle), 0, 0)? == start);
    ensure!(frame(release(a, Middle), 0, 0)? == start);
    let extended = frame(motion(b, Some(Left)), 0, 0)?;
    ensure!(
        extended != start && extended != empty,
        "Preview did not grow"
    );
    let selected = frame(release(b, Left), 15, 1)?;
    frame(motion(a, None), 15, 1)?;
    studio.update(cx, |s, cx| s.act(Action::Undo, win, cx));
    win.draw(cx).clear(cx);
    let s = studio.read(cx);
    ensure!(s.count == 0 && s.undo.is_empty() && s.redo.len() == 1);
    ensure!(
        s.map_checksum(win, &win.render_to_image()?)? == empty,
        "Undo did not restore the map"
    );
    println!(
        "Verified selection frames empty={empty} start={start} extended={extended} selected={selected}"
    );
    Ok(())
}

async fn change_ranges(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    world: Arc<World>,
    changes: &async_channel::Receiver<()>,
    metric: Metric,
) -> Result<()> {
    cx.update_window(handle, |root, _, cx| {
        root.downcast::<Studio>().unwrap().update(cx, |s, _| {
            s.accept_index(world);
            s.camera.scale = 6.;
            s.map.overlay = Overlay::preset(metric);
            s.map.data = match metric {
                Metric::Path => "region/InhabitedTime",
                Metric::Blocks => "stone",
                _ => "",
            }
            .into();
        });
    })?;
    let mut hashes = [(0, 0); 2];
    let mut times = Vec::new();
    for run in 0..10 {
        let range = run % 2;
        // Establish a fresh reference for each range before testing reuse.
        if run == 1 {
            cx.update_window(handle, |root, _, cx| {
                root.downcast::<Studio>()
                    .unwrap()
                    .update(cx, |s, _| s.demand.clear_rows());
            })?;
        }
        let start = Instant::now();
        cx.update_window(handle, |root, _, cx| {
            root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                s.map.high = ["12000", "2400"][range].into();
                s.control(Control::Apply);
                cx.notify();
            });
        })?;
        let (missing, _) = wait_for_tiles(cx, handle, changes, 24).await?;
        let ms = start.elapsed().as_secs_f64() * 1000.;
        ensure!(missing == 24, "Expected all 24 tiles to be recolored");
        let (frame, hash, tiles) = cx.update_window(handle, |root, win, cx| -> Result<_> {
            let studio = root.downcast::<Studio>().unwrap();
            let s = studio.read(cx);
            let mut images = s.images.iter().collect::<Vec<_>>();
            images.sort_unstable_by_key(|(region, _)| **region);
            let hash = images.into_iter().fold(0, |seed, (_, image)| {
                twox_hash::XxHash32::oneshot(seed, image.image.as_bytes(0).unwrap())
            });
            let frame = win.render_to_image()?;
            let map = s.map_checksum(win, &frame)?;
            Ok((frame, map, hash))
        })??;
        println!("run {run} range={range} latency_ms={ms:.2} hash={hash} tiles={tiles}");
        if let Some(dir) = std::env::var_os("MCA_SELECTOR_RANGE_FRAMES") {
            let path = std::path::PathBuf::from(dir).join(format!("{range}-{hash}.png"));
            if !path.exists() {
                frame.save(path)?;
            }
        }
        if run < 2 {
            hashes[range] = (hash, tiles);
        } else {
            ensure!(
                (hash, tiles) == hashes[range],
                "{metric:?} colors changed on pass {run}"
            );
            times.push(ms);
        }
    }
    ensure!(
        hashes[0].0 != hashes[1].0 && hashes[0].1 != hashes[1].1,
        "The two ranges look identical"
    );
    times.sort_by(f64::total_cmp);
    println!("Median {:.2} ms", (times[3] + times[4]) / 2.);
    Ok(())
}

// Repeat the same changes with different file limits. Evict only finished
// tiles, outside the timing interval, so every view requires a full redraw.
async fn height_views(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    world: Arc<World>,
    changes: &async_channel::Receiver<()>,
) -> Result<()> {
    use mca_selector::tiles::{Tiles, cache_path};
    let mut cache = Tiles::open_world(&world, &cache_path()?, Display::default())?;
    let views = [
        VerticalView::Below(62),
        VerticalView::Layer(52),
        VerticalView::Caves(63),
        VerticalView::Below(55),
        VerticalView::Layer(57),
    ];
    let mut hashes = Vec::new();
    for (run, limit) in [0, 1, 4, 4, 1, 0].into_iter().enumerate() {
        cx.update_window(handle, |root, _, cx| {
            root.downcast::<Studio>().unwrap().update(cx, |s, _| {
                if run == 0 {
                    s.accept_index(world.clone());
                    s.camera.scale = 24.;
                    s.camera.x = 0.;
                    s.camera.z = 0.;
                }
                s.demand.release_sources();
                s.processing.active.max_loaded_files = Some(limit);
            });
        })?;
        let mut total = Duration::ZERO;
        let mut peak = 0;
        for (step, view) in views.into_iter().enumerate() {
            cache.clear_visible([-1, -1, 0, 0])?;
            let start = Instant::now();
            cx.update_window(handle, |root, _, cx| {
                root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                    s.set_view(view);
                    cx.notify();
                });
            })?;
            let (missing, _) = wait_for_tiles(cx, handle, changes, 4).await?;
            if step != 0 {
                total += start.elapsed();
            }
            ensure!(missing == 4, "Expected four fresh tiles");
            let (hash, (count, bytes)) =
                cx.update_window(handle, |root, win, cx| -> Result<_> {
                    let studio = root.downcast::<Studio>().unwrap();
                    let s = studio.read(cx);
                    let frame = win.render_to_image()?;
                    Ok((s.map_checksum(win, &frame)?, s.demand.source_usage()))
                })??;
            ensure!(
                count == limit,
                "Expected {limit} retained regions, got {count}"
            );
            ensure!(bytes <= 128 * 1024 * 1024, "Source budget exceeded");
            peak = peak.max(bytes);
            if run == 0 {
                hashes.push(hash);
            } else {
                ensure!(
                    hash == hashes[step],
                    "Frame changed at {view:?}, limit {limit}"
                );
            }
        }
        println!(
            "height files={limit} peak_bytes={peak} four_changes_ms={:.2}",
            total.as_secs_f64() * 1000.
        );
    }
    ensure!(
        hashes.windows(2).all(|p| p[0] != p[1]),
        "Height switch left an old image"
    );
    Ok(())
}

// Each workflow uses the same viewport over the center of the fixture. Wait for
// actual notifications and include the completed draw in the measured time.
async fn wait_for_tiles(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    changes: &async_channel::Receiver<()>,
    expected: usize,
) -> Result<(usize, usize)> {
    let mut missing = None;
    let mut peak = 0;
    loop {
        let (ready, pending, failed, pixels) = cx.update_window(handle, |root, win, cx| {
            win.draw(cx).clear(cx);
            let studio = root.downcast::<Studio>().unwrap();
            let s = studio.read(cx);
            (
                s.ready_tiles,
                s.pending.len(),
                s.failed.len(),
                s.retained_pixels(),
            )
        })?;
        peak = peak.max(pixels);
        ensure!(failed == 0 && ready <= expected, "Unexpected tile count");
        let initial = *missing.get_or_insert(expected - ready);
        if ready == expected && pending == 0 {
            return Ok((initial, peak));
        }
        ensure!(changes.recv().await.is_ok(), "Map did not settle");
    }
}

async fn filter_searches(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    world: Arc<World>,
    changes: &async_channel::Receiver<()>,
    search: Search,
) -> Result<()> {
    use mca_selector::query::syntax::STATUS_NAMES;
    use rule_builder::{Edit, Pick};
    use status_picker::Choice;
    // The generated world has only full chunks. Reconstruct the requested
    // subset independently and verify every coordinate after drawing.
    let subset = !matches!(search, Search::Status);
    let expanding = matches!(search, Search::Neighbors | Search::Radius);
    let (min, max) = world.chunk_bounds().expect("nonempty generated fixture");
    let ticks = |x: i32, z: i32| (193 * i64::from(x) + 317 * i64::from(z)).rem_euclid(12000);
    let mut expected_mask = Selection::default();
    let total = if subset {
        for (&region, occupied) in &world.regions {
            let mut selected = *occupied;
            for i in occupied.indices() {
                let (x, z) = region.chunk(i);
                let include = match search {
                    Search::Coordinates => x >= -7 && z < 6,
                    // The fixture fills every Z. Growing x < -128 by
                    // 128 chunks reaches x = -1 everywhere and stops.
                    Search::Radius => x < 0,
                    Search::Neighbors => [(x, z), (x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)]
                        .into_iter()
                        .any(|(a, b)| {
                            (min.0..=max.0).contains(&a)
                                && (min.1..=max.1).contains(&b)
                                && ticks(a, b) < 1200
                        }),
                    Search::Combined => ticks(x, z) < 6000,
                    Search::Status => unreachable!(),
                };
                selected.set(i, include);
            }
            if !selected.is_empty() {
                expected_mask.set_mask(region, selected);
            }
        }
        world.count_selected(&expected_mask)
    } else {
        world.count
    };
    cx.update_window(handle, |root, _, cx| {
        root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
            s.accept_index(world);
            s.camera.scale = 6.;
            s.status = "Ready".into();
            s.filter.query = "Status = empty".into();
            cx.notify();
        });
    })?;
    wait_for_tiles(cx, handle, changes, 24).await?;
    let map = |cx: &mut AsyncApp, expected, name: &str| -> Result<u32> {
        cx.update_window(handle, |root, win, cx| {
            win.draw(cx).clear(cx);
            let studio = root.downcast::<Studio>().unwrap();
            let s = studio.read(cx);
            ensure!(
                !s.busy && !s.error && s.count == expected,
                "{name} expected {expected}, got {} ({})",
                s.count,
                s.status
            );
            if subset && expected != 0 {
                ensure!(
                    s.selected.as_ref() == &expected_mask,
                    "Wrong selection after {name}"
                );
            }
            let frame = win.render_to_image()?;
            if let Some(path) = std::env::var_os("MCA_SELECTOR_FILTER_FRAMES") {
                frame.save(PathBuf::from(path).join(format!("{name}.png")))?;
            }
            s.map_checksum(win, &frame)
        })?
    };
    let empty = map(cx, 0, "before")?;
    let mut highlight = None;
    let mut warm = Vec::new();
    const WARMUPS: usize = 1;
    // Alternate a nonempty mask and an empty mask, ending with a highlight.
    for run in 0..11 {
        let select = run % 2 == 0;
        let expected = if select { total } else { 0 };
        let (start, progress) = cx.update_window(handle, |root, win, cx| {
            let studio = root.downcast::<Studio>().unwrap();
            studio.update(cx, |s, cx| {
                if expanding {
                    let (radius, query, reset) = match search {
                        Search::Neighbors => ("1", "InhabitedTime < 1200", "InhabitedTime < 0"),
                        Search::Radius => ("128", "xPos < -128", "xPos < -128 AND xPos >= -128"),
                        _ => unreachable!(),
                    };
                    s.filter.radius = radius.into();
                    s.filter.query = if select { query } else { reset }.into();
                    return;
                }
                if matches!(search, Search::Coordinates) {
                    s.filter.query = match run {
                        0 | 4 | 8 => "xPos >= -7 AND zPos < 6",
                        2 | 6 | 10 => "!(xPos < -7 OR zPos >= 6)",
                        _ => "zPos < 6 AND xPos >= -7 AND zPos >= 6",
                    }
                    .into();
                    return;
                }
                if matches!(search, Search::Combined) {
                    s.filter.query = match run {
                        1 => "Status = empty",
                        0 | 2 => "InhabitedTime < 6000 AND Status = full",
                        4 | 10 => "Status = empty OR InhabitedTime < 6000",
                        // The initial activity scan checked both axes. Combine
                        // them with an existing column without a second scan.
                        7 => "xPos < -7 AND zPos < 12 AND InhabitedTime < 0",
                        8 => "xPos >= -1024 AND zPos < 1024 AND InhabitedTime < 6000",
                        6 => "InhabitedTime < 6000",
                        _ => "Status != full AND InhabitedTime > 0",
                    }
                    .into();
                    return;
                }
                // The first three searches are full, 'full', 'minecraft:full'.
                // Alternate exact empty/full after both toggles have been exercised.
                let stage = if run == 1 || select { "full" } else { "empty" };
                let i = STATUS_NAMES.iter().position(|&n| n == stage).unwrap();
                for edit in [
                    Edit::Open,
                    Edit::Pick(Pick::Stage),
                    Edit::Status(Choice::Stage(i)),
                ] {
                    s.act(Action::Rules(edit), win, cx);
                }
                if run == 1 {
                    s.act(Action::Rules(Edit::Status(Choice::Exact)), win, cx);
                } else if run == 2 {
                    s.act(Action::Rules(Edit::Status(Choice::Namespace)), win, cx);
                }
            });
            win.draw(cx).clear(cx);
            let start = Instant::now();
            let action = if subset {
                Action::Filter(filter_panel::Purpose::Select)
            } else {
                Action::Rules(Edit::Run)
            };
            studio.update(cx, |s, cx| s.act(action, win, cx));
            let s = studio.read(cx);
            ensure!(s.busy && s.builder.is_none(), "{}", s.status);
            Ok::<_, anyhow::Error>((start, s.scan.as_ref().unwrap().progress.clone()))
        })??;
        let mut first_preview = None;
        let bytes = loop {
            ensure!(changes.recv().await.is_ok(), "Filter did not finish");
            // Only report a draw that started after the central mask was
            // available. A warm query can finish before any progress frame.
            // The radius-128 result stops at x = -1. Time the central
            // tile on the highlighted side of that boundary.
            let center = if matches!(search, Search::Radius) {
                Region(-1, 0)
            } else {
                Region(0, 0)
            };
            let early = if run == 0 && first_preview.is_none() {
                progress.preview_mask(center, Default::default())
            } else {
                None
            };
            if let Some(bytes) = cx.update_window(handle, |root, win, cx| -> Result<_> {
                win.draw(cx).clear(cx);
                let studio = root.downcast::<Studio>().unwrap();
                let s = studio.read(cx);
                if s.busy
                    && let Some(mask) = early
                {
                    let ms = start.elapsed().as_secs_f64() * 1000.;
                    ensure!(s.count == 0 && s.undo.is_empty());
                    let expected = if subset {
                        expected_mask.mask(center)
                    } else {
                        mca_selector::selection::Mask::FULL
                    };
                    ensure!(mask == expected, "Wrong center preview");
                    println!(
                        "Center preview at {ms:.2} ms after {} regions",
                        progress.completed()
                    );
                    first_preview = Some(ms);
                    if let Some(path) = std::env::var_os("MCA_SELECTOR_FILTER_FRAMES") {
                        let frame = win.render_to_image()?;
                        ensure!(s.map_checksum(win, &frame)? != empty, "Preview not visible");
                        frame.save(PathBuf::from(path).join("preview.png"))?;
                    }
                }
                Ok((!s.busy).then(|| s.filter.index.bytes()))
            })?? {
                break bytes;
            }
        };
        let ms = start.elapsed().as_secs_f64() * 1000.;
        ensure!(
            bytes > 0 && progress.used_index() == (run >= WARMUPS),
            "Unexpected index use on run {run}, allocated {bytes} bytes"
        );
        let hash = map(cx, expected, &format!("result-{run}"))?;
        ensure!(
            if select {
                hash != empty && hash == *highlight.get_or_insert(hash)
            } else {
                hash == empty
            },
            "Wrong map after search {run}"
        );
        println!("run {run} selected={expected} bytes={bytes} latency_ms={ms:.2} hash={hash}");
        // For radius searches the empty runs only reset the map. Time
        // the five cached expansions separately from those resets.
        if run >= WARMUPS && (select || !expanding) {
            warm.push(ms);
        }
    }
    for (action, name, count, hash) in [
        (Action::Undo, "undo", 0, empty),
        (Action::Redo, "redo", total, highlight.unwrap()),
    ] {
        cx.update_window(handle, |root, win, cx| {
            root.downcast::<Studio>()
                .unwrap()
                .update(cx, |s, cx| s.act(action, win, cx));
        })?;
        ensure!(map(cx, count, name)? == hash, "Map changed after {name}");
    }
    warm.sort_by(f64::total_cmp);
    let middle = warm.len() / 2;
    println!(
        "Median {:.2} ms",
        (warm[(warm.len() - 1) / 2] + warm[middle]) / 2.
    );
    Ok(())
}
