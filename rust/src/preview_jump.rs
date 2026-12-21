//! Exercise the desktop scheduler and renderer on a real, invisible Windows
//! swap chain. See the benchmark guide for fixture and cache setup.
use super::*;
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};

#[test]
#[ignore = "Requires a large generated terrain fixture and a Windows GPU"]
fn zoom_during_activity() -> Result<()> {
    measure(Exercise::Zoom)
}

#[test]
#[ignore = "Requires a generated --side 12 --terrain world and a Windows GPU"]
fn pan_back_and_forth() -> Result<()> {
    measure(Exercise::Pan)
}

#[test]
#[ignore = "Requires a generated --side 12 --terrain world and a Windows GPU"]
fn change_activity_range() -> Result<()> {
    measure(Exercise::Range)
}

enum Exercise {
    Zoom,
    Pan,
    Range,
}

fn measure(exercise: Exercise) -> Result<()> {
    let path = std::env::var("MCA_SELECTOR_BENCH_WORLD")?;
    let world = Arc::new(World::open(std::path::Path::new(&path))?);
    if !matches!(exercise, Exercise::Zoom) {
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
                match exercise {
                    Exercise::Pan => return pan_views(cx, handle, world, &changes).await,
                    Exercise::Range => return change_ranges(cx, handle, world, &changes).await,
                    Exercise::Zoom => {}
                }
                let mut times = Vec::new();
                for run in 0..9 {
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
                        queued == 16 * rayon::current_num_threads().min(3),
                        "Expected a distant terrain batch, got {queued}"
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
                    let ready = loop {
                        let (pending, ready, failed, batches) =
                            cx.update_window(handle, |root, window, cx| {
                                window.draw(cx).clear(cx);
                                let studio = root.downcast::<Studio>().unwrap();
                                let s = studio.read(cx);
                                (s.pending.len(), s.ready_tiles, s.failed.len(), s.batches)
                            })?;
                        ensure!(failed == 0, "Failed tiles after zoom");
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
                    println!("run {run} queued={queued} ready={ready} latency_ms={elapsed:.2}");
                    if run >= 2 {
                        times.push(elapsed);
                    }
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
            let (missing_here, retained) = wait_for_tiles(cx, handle, changes).await?;
            missing += missing_here;
            peak = peak.max(retained);
            total += start.elapsed();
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
    println!("Frames {hashes:?}");
    println!("Median {:.3} ms", steps[steps.len() / 2]);
    Ok(())
}

async fn change_ranges(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    world: Arc<World>,
    changes: &async_channel::Receiver<()>,
) -> Result<()> {
    cx.update_window(handle, |root, _, cx| {
        root.downcast::<Studio>().unwrap().update(cx, |s, _| {
            s.accept_index(world);
            s.camera.scale = 6.;
        });
    })?;
    let mut hashes = [(0, 0); 2];
    let mut times = Vec::new();
    for run in 0..10 {
        let range = run % 2;
        let start = Instant::now();
        cx.update_window(handle, |root, _, cx| {
            root.downcast::<Studio>().unwrap().update(cx, |s, cx| {
                s.map.high = ["12000", "2400"][range].into();
                s.control(Control::Apply);
                cx.notify();
            });
        })?;
        let (missing, _) = wait_for_tiles(cx, handle, changes).await?;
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
                "Activity colors changed on pass {run}"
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

// Both workflows use the same viewport over a 12 × 12 fixture. Wait for
// actual notifications and include the completed draw in the measured time.
async fn wait_for_tiles(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    changes: &async_channel::Receiver<()>,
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
        ensure!(failed == 0 && ready <= 24, "Unexpected tile count");
        let initial = *missing.get_or_insert(24 - ready);
        if ready == 24 && pending == 0 {
            return Ok((initial, peak));
        }
        ensure!(changes.recv().await.is_ok(), "Map did not settle");
    }
}
