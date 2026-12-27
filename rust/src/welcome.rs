//! Lightweight terrain illustration for the empty state. It needs no save,
//! network access, tile workers or disk cache.
use super::*;
use image::{Rgba, RgbaImage};

const WIDTH: u32 = 368;
const HEIGHT: u32 = 248;
const SIDE: i32 = 22;

fn shade(rgb: u32, light: u32) -> Rgba<u8> {
    // GPUI uploads blue first.
    let [b, g, r, _] = rgb.to_le_bytes();
    let [b, g, r] = [b, g, r].map(|c| (u32::from(c) * light / 255).min(255) as u8);
    Rgba([b, g, r, 255])
}

/// Isometric column. Adjacent tops share exact edges at a 2:1 slope.
fn column(
    image: &mut RgbaImage,
    center: i32,
    y: i32,
    radius: i32,
    depth: i32,
    top: u32,
    side: u32,
) {
    for dx in -radius..radius {
        let inset = dx.max(-dx - 1) / 2;
        let x = (center + dx) as u32;
        let edge = y + radius - inset;
        let face = if dx < 0 { 183 } else { 126 };
        for row in y + inset..edge {
            image.put_pixel(x, row as u32, shade(top, 255));
        }
        for row in edge..edge + depth {
            let color = if row - edge < 2 { top } else { side };
            image.put_pixel(x, row as u32, shade(color, face));
        }
    }
}

fn terrain() -> RgbaImage {
    let mut image = RgbaImage::new(WIDTH, HEIGHT);
    // Draw from the far corner forward, with a shallow winding river.
    for z in 0..SIDE {
        let river = 10.8 + 3.5 * (z as f32 * 0.39).sin();
        for x in 0..SIDE {
            let noise = ((x * 37 + z * 83 + x * z * 23 + x * x * 11) % 53) as u32;
            let bank = (x as f32 - river).abs();
            let peak = |cx: i32, cz: i32| (x - cx).abs() + (z - cz).abs();
            let ridge = (9 - peak(5, 5)).max(7 - peak(18, 9)).max(4 - peak(6, 18));
            let h = if bank < 1.5 {
                0
            } else if bank < 2.7 {
                1
            } else {
                ridge.max(2).min(bank as i32)
            };
            let stone = if noise < 23 { 0x516375 } else { 0x465869 };
            let (top, side) = match h {
                0 if bank < 0.8 => (0x2594b6, 0x266b98),
                0 => (0x38b8c4, 0x33839e),
                1 => (0xe2cb8a, 0xb59161),
                2..=4 => ([0x67bc78, 0x75c97c, 0x88d783][noise as usize % 3], 0x977455),
                5 => (0x4b986d, stone),
                6 => (0x97adb2, stone),
                _ => (0xe0f7f6, 0x9dbfc8),
            };
            let cx = WIDTH as i32 / 2 + (x - z) * 8;
            let y = 54 + (x + z) * 4 - h * 6;
            column(&mut image, cx, y, 8, h * 6 + 14, top, side);
            if (2..=4).contains(&h) && noise < 10 && x > 0 && z > 0 {
                column(&mut image, cx, y - 4, 2, 7, 0x775239, 0x775239);
                column(&mut image, cx, y - 10, 6, 6, 0x188664, 0x136350);
                column(&mut image, cx, y - 15, 4, 6, 0x39a577, 0x258a64);
                column(&mut image, cx, y - 18, 2, 4, 0x70ddb0, 0x2f9868);
            }
        }
    }
    image
}

impl Studio {
    pub(super) fn welcome_settings(&self, cx: &mut Context<Self>) -> Div {
        let content = div()
            .flex()
            .flex_col()
            .p_4()
            .gap_4()
            .child(self.thread_panel(cx))
            .child(div().h(px(1.)).bg(rgb(EDGE)))
            .child(self.timing_panel(cx));
        self.titled_panel(
            ScrollPanel::Settings,
            "Settings",
            Action::Settings,
            content,
            cx,
        )
    }

    pub(super) fn welcome(&mut self, cx: &mut Context<Self>) -> Div {
        let image = self
            .welcome_image
            .get_or_insert_with(|| Arc::new(RenderImage::new([image::Frame::new(terrain())])))
            .clone();
        let illustration = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let _ = window.paint_image_with_options(
                    bounds,
                    bounds,
                    Default::default(),
                    image,
                    0,
                    ImagePaintOptions {
                        sampling: ImageSampling::Nearest,
                        grayscale: false,
                    },
                );
            },
        )
        .w(px(WIDTH as f32))
        .h(px(HEIGHT as f32));
        let body = div()
            .flex_1()
            .h_full()
            .min_w_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(rgb(0x0e151e))
            .px_5()
            .gap_3()
            .text_center()
            .child(illustration);
        if let Some(picker) = &self.dimension_picker {
            return body.child(picker.summary(cx));
        }
        body.child(
            div()
                .mt_2()
                .text_size(px(30.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(tr("Explore a Minecraft world")),
        )
        .child(div().text_color(rgb(MUTED)).child(tr(
            "Choose a Java Edition save or try the generated island map.",
        )))
        .child(
            row()
                .mt_2()
                .child(button(
                    cx,
                    "Choose folder",
                    Action::Job(Command::Open),
                    true,
                ))
                .child(button(
                    cx,
                    "Try sample world",
                    Action::Job(Command::Demo),
                    false,
                )),
        )
        .child(self.saves_panel(cx))
    }
}

#[cfg(test)]
mod tests {
    #[gpui::test]
    fn startup_settings_do_not_require_a_world(cx: &mut gpui::TestAppContext) {
        use super::*;
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        cx.simulate_keystrokes("ctrl-,");
        view.update_in(cx, |s, window, cx| {
            assert!(s.sidebar == Sidebar::Settings && !s.map.open && s.world.is_none());
            s.act(Action::Edit(Field::WriteThreads), window, cx);
            assert!(s.sidebar == Sidebar::Settings);
        });
        cx.simulate_input("0");
        cx.simulate_keystrokes("enter");
        view.update_in(cx, |s, window, cx| {
            assert!(s.sidebar == Sidebar::Settings && s.error && !s.busy);
            assert_eq!(s.processing.active.writers(), 4);
            assert_eq!(s.processing.write, "0");
            s.act(Action::Edit(Field::WriteThreads), window, cx);
        });
        cx.simulate_input("3");
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |s, _| {
            assert!(s.sidebar == Sidebar::Settings && s.editing.is_none());
            assert_eq!(s.processing.write, "0");
        });
        view.update_in(cx, |s, window, cx| {
            s.processing.write = "4".into();
            s.act(Action::Edit(Field::MaxLoadedFiles), window, cx);
        });
        cx.simulate_input("129");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            assert!(s.sidebar == Sidebar::Settings && s.error && !s.busy);
            assert_eq!(s.processing.files, "129");
            assert_eq!(s.processing.active.loaded_files(), 1);
        });
        cx.simulate_keystrokes("escape");
        view.update_in(cx, |s, window, cx| {
            assert!(s.sidebar == Sidebar::Main && s.world.is_none());
            s.act(Action::Settings, window, cx);
            assert!(s.sidebar == Sidebar::Settings);
            s.act(Action::Settings, window, cx);
            assert!(s.sidebar == Sidebar::Main);
        });
    }

    #[test]
    fn illustration_is_padded_and_fits_a_single_small_texture() {
        let art = super::terrain();
        assert!(art.as_raw().len() < 384 * 1024);
        let mut opaque = 0;
        for (x, y, pixel) in art.enumerate_pixels() {
            if pixel[3] != 0 {
                assert!(x > 0 && y > 0 && x + 1 < art.width() && y + 1 < art.height());
                opaque += 1;
            }
        }
        assert!(opaque > 30_000);
    }
}
