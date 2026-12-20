//! End-to-end verification of the actual Windows renderer, using an invisible window.
#![cfg(all(feature = "desktop", windows))]
use anyhow::{Result, ensure};
use gpui::{
    App, AppContext, Bounds, Context, ImagePaintOptions, ImageSampling, IntoElement, Render,
    RenderImage, Styled, Window, WindowBounds, WindowOptions, canvas, point, px, size,
};
use std::sync::Arc;

struct Stripes(Arc<RenderImage>);

impl Render for Stripes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let image = self.0.clone();
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let row = |y: f32| {
                    Bounds::new(
                        bounds.origin + point(px(0.), px(y)),
                        size(px(128.), px(32.)),
                    )
                };
                for (y, sampling) in [(0., ImageSampling::Nearest), (32., ImageSampling::Linear)] {
                    let area = row(y);
                    window
                        .paint_image_with_options(
                            area,
                            area,
                            Default::default(),
                            image.clone(),
                            0,
                            ImagePaintOptions {
                                sampling,
                                grayscale: false,
                            },
                        )
                        .unwrap();
                }
                let area = row(64.);
                window
                    .paint_image(area, area, Default::default(), image.clone(), 0, false)
                    .unwrap();
                // A crop narrower than one source pixel must stay within this atlas tile.
                let full = row(96.);
                window.paint_quad(gpui::fill(full, gpui::rgb(0)));
                let edge =
                    Bounds::new(full.origin + point(px(120.), px(0.)), size(px(8.), px(32.)));
                window
                    .paint_image_with_options(
                        edge,
                        full,
                        Default::default(),
                        image,
                        0,
                        ImagePaintOptions {
                            sampling: ImageSampling::Nearest,
                            grayscale: false,
                        },
                    )
                    .unwrap();
            },
        )
        .w(px(128.))
        .h(px(128.))
    }
}

fn check(window: &mut Window, cx: &mut App) -> Result<()> {
    window.draw(cx).clear(cx);
    let image = window.render_to_image()?;
    let scale = window.scale_factor();
    let at = |v: u32| (v as f32 * scale).round() as u32;
    ensure!(
        image.width() >= at(128) && image.height() >= at(128),
        "Unexpected readback size {:?} at scale {scale}",
        image.dimensions()
    );
    let row = |y| {
        (at(32)..at(96))
            .map(|x| image.get_pixel(x, at(y))[0])
            .collect::<Vec<_>>()
    };
    let sharp = row(16);
    let linear = row(48);
    ensure!(linear == row(80), "The default sampler changed");
    let mixed = linear.iter().filter(|&&v| (1..255).contains(&v)).count();
    ensure!(mixed > 8, "Expected interpolated pixels");
    ensure!(
        sharp.iter().all(|&v| v == 0 || v == 255),
        "Unexpected interpolation"
    );
    ensure!(sharp.first() == Some(&0) && sharp.last() == Some(&255));
    ensure!(sharp.windows(2).filter(|v| v[0] != v[1]).count() == 1);
    ensure!(
        image.get_pixel(at(116), at(112))[0] == 0 && image.get_pixel(at(124), at(112))[0] == 255,
        "Cropped edge escaped its tile"
    );
    println!(
        "{} pixels across the edge, {mixed} interpolated with smoothing, zero without",
        sharp.len()
    );
    Ok(())
}

#[test]
#[ignore = "Requires a Windows desktop and Direct3D 11"]
fn gpu_sampling_at_a_block_boundary() -> Result<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    gpui_platform::application().run(move |cx| {
        let task = cx.open_window(
            WindowOptions {
                show: false,
                focus: false,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(320.), px(240.)),
                    cx,
                ))),
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| {
                    let bitmap = image::RgbaImage::from_fn(2, 2, |x, _| {
                        let v = if x == 0 { 0 } else { 255 };
                        image::Rgba([v, v, v, 255])
                    });
                    Stripes(Arc::new(RenderImage::new([image::Frame::new(bitmap)])))
                })
            },
        );
        cx.spawn(async move |cx| {
            let result: Result<()> = async {
                let handle = task.await?.into();
                // Hidden windows have a 1x1 swap chain until Windows delivers WM_SIZE.
                cx.update_window(handle, |_, window, _| {
                    window.resize(size(px(384.), px(256.)))
                })?;
                let start = std::time::Instant::now();
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(10))
                        .await;
                    if cx.update_window(handle, |_, window, _| {
                        window.viewport_size().width >= px(360.)
                    })? {
                        break;
                    }
                    ensure!(
                        start.elapsed().as_secs() < 5,
                        "Timed out waiting for the hidden window to resize"
                    );
                }
                cx.update_window(handle, |_, window, cx| check(window, cx))?
            }
            .await;
            let _ = tx.send(result);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    rx.recv()?
}
