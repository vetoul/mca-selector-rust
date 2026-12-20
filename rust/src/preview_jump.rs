//! Exercise the desktop scheduler and renderer on a real, invisible Windows
//! swap chain. See the benchmark guide for fixture and cache setup.
use super::*;
use anyhow::{Result, ensure};
use std::time::{Duration, Instant};

#[test]
#[ignore = "Requires a large generated terrain fixture and a Windows GPU"]
fn zoom_during_activity() -> Result<()> {
    let path = std::env::var("MCA_SELECTOR_BENCH_WORLD")?;
    let world = Arc::new(World::open(std::path::Path::new(&path))?);
    ensure!(
        matches!(world.regions.len(), 2116 | 4096),
        "Use a generated world with 46 or 64 regions per side"
    );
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
