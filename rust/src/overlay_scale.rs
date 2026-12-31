//! Use the same integer range and colors as the overlay, including custom
//! hues and the Java smoothing palette. Keep the scale outside the map crop.
use super::*;
use mca_selector::overlay::{Metric, Overlay};

const STEPS: usize = 64;

// GPUI's debug selectors are disabled in optimized builds. Record the actual
// ramp bounds for clicks and compact-window tests on this UI thread.
#[cfg(test)]
thread_local! {
    pub(super) static RAMP: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

pub(super) fn colors(overlay: &Overlay) -> [u32; STEPS] {
    let low = i128::from(overlay.low);
    let span = i128::from(overlay.high) - low;
    let steps = (STEPS - 1) as i128;
    std::array::from_fn(|i| {
        // Round to the nearest attainable value. A binary range should
        // spend half the scale at each color.
        let value = low + (span * i as i128 + steps / 2) / steps;
        let [r, g, b, _] = overlay.color(value as i64).to_le_bytes();
        u32::from_be_bytes([0, r, g, b])
    })
}

fn position(overlay: &Overlay, value: i64) -> f32 {
    let low = i128::from(overlay.low);
    let span = i128::from(overlay.high) - low;
    ((i128::from(value) - low) as f32 / span as f32).clamp(0., 1.)
}

fn endpoint(metric: Metric, n: i64) -> String {
    if matches!(metric, Metric::DataVersion | Metric::Timestamp) {
        n.to_string()
    } else if n < 0 {
        format!("−{}", formatted(n.unsigned_abs()))
    } else {
        formatted(n as u64)
    }
}

fn ramp(overlay: &Overlay, value: Option<i64>) -> impl IntoElement + Styled + use<> {
    let colors = colors(overlay);
    let marker = value.map(|v| position(overlay, v));
    canvas(
        |_, _, _| (),
        move |bounds, _, win, _| {
            #[cfg(test)]
            RAMP.set(Some(bounds));
            let width = f32::from(bounds.size.width);
            if width < 6. {
                return;
            }
            let stripe = |x: f32, w: f32, h: f32| {
                Bounds::new(
                    point(bounds.left() + px(x), bounds.center().y - px(h / 2.)),
                    size(px(w), px(h)),
                )
            };
            let step = width / STEPS as f32;
            for (i, color) in colors.into_iter().enumerate() {
                let x = step * i as f32;
                win.paint_quad(fill(stripe(x, step, 7.), rgb(color)));
            }
            if let Some(fraction) = marker {
                let x = (width * fraction).clamp(2., width - 2.);
                win.paint_quad(fill(stripe(x - 2., 4., 15.), rgb(BASE)));
                win.paint_quad(fill(stripe(x - 1., 2., 13.), rgb(0xffffff)));
            }
        },
    )
    .h(px(16.))
}

// Build the preview once per successful application, never on a mouse move.
// Bound bytes as well as graphemes because a single combining sequence can
// be as long as the entire input field.
pub(super) fn caption(metric: Metric, data: &str) -> Option<SharedString> {
    use unicode_segmentation::UnicodeSegmentation;
    if !matches!(metric, Metric::Blocks | Metric::Path) {
        return None;
    }
    let mut label = String::new();
    for (i, part) in data.trim().graphemes(true).enumerate() {
        if i == 50 || label.len() + part.len() > 200 {
            label.push('…');
            break;
        }
        for c in part.chars() {
            if matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
                continue;
            }
            label.push(if c.is_control() || c.is_whitespace() {
                ' '
            } else {
                c
            });
        }
    }
    (!label.is_empty()).then(|| label.into())
}

pub(super) fn applied(map: &map_controls::Settings, value: Option<i64>) -> Div {
    let ramp = scale(&map.overlay, value);
    let Some(caption) = &map.applied_caption else {
        return ramp;
    };
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .child(
            div()
                .w_full()
                .truncate()
                .text_size(px(12.))
                .text_color(rgb(ACCENT))
                .child(caption.clone()),
        )
        .child(ramp)
}

pub(super) fn scale(overlay: &Overlay, value: Option<i64>) -> Div {
    let low = endpoint(overlay.metric, overlay.low);
    let high = endpoint(overlay.metric, overlay.high);
    let scale = div()
        .w_full()
        .flex()
        .flex_none()
        .text_size(px(11.))
        .text_color(rgb(FG))
        .whitespace_nowrap();
    let ramp = ramp(overlay, value);
    if low.chars().count() + high.chars().count() > 23 {
        // Full signed 64-bit limits can each be wider than half the panel.
        scale
            .flex_col()
            .child(low)
            .child(ramp.w_full())
            .child(div().self_end().child(high))
    } else {
        scale
            .items_center()
            .gap_2()
            .child(low)
            .child(ramp.flex_1().min_w_0())
            .child(high)
    }
}

impl Studio {
    pub(super) fn overlay_sample(&self, overview: bool) -> Option<i64> {
        if overview || !self.map.active {
            return None;
        }
        let (x, z) = self.hover?.chunk;
        let (region, slot) = Region::at(x, z);
        let generated = self.world.as_ref()?.regions.get(&region)?;
        let image = self.images.get(&region)?;
        if !generated.contains(slot)
            || image
                .unreadable
                .as_ref()
                .is_some_and(|d| d.slots.contains(slot))
        {
            return None;
        }
        Some(image.values.as_ref()?[slot])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn integer_steps_and_hover_match_the_painted_colors() {
        let rgb = |o: &Overlay, v| {
            let [r, g, b, _] = o.color(v).to_le_bytes();
            u32::from_be_bytes([0, r, g, b])
        };
        let mut metric = Overlay::preset(Metric::DataVersion);
        metric.high = 1;
        metric.low = 0;
        let binary = colors(&metric);
        assert!(binary[..32].iter().all(|&c| c == rgb(&metric, 0)));
        assert!(binary[32..].iter().all(|&c| c == rgb(&metric, 1)));
        assert_eq!(position(&metric, -7), 0.);
        assert_eq!(position(&metric, i64::MAX), 1.);
        for smooth in [false, true] {
            let mut o = Overlay::parse(Metric::LastUpdate, "0", "1", Some((0.35, 0.95)))
                .unwrap()
                .with_smoothing(smooth);
            o.low = i64::MIN;
            o.high = i64::MAX;
            let ramp = colors(&o);
            assert_eq!(ramp[0], rgb(&o, i64::MIN));
            assert_eq!(ramp[STEPS - 1], rgb(&o, i64::MAX));
            assert_eq!(position(&o, 0), 0.5);
        }
    }

    #[test]
    fn caption_bounds_unicode_and_never_includes_script_data() {
        let path = "region/複合\n値\u{202e}/\t要素";
        assert_eq!(
            caption(Metric::Path, path).as_deref(),
            Some("region/複合 値/ 要素")
        );
        let first = "e\u{301}".repeat(50);
        let text = format!("{first}🌲");
        assert_eq!(
            caption(Metric::Path, &text).unwrap().to_string(),
            format!("{first}…")
        );
        let oversized = format!("region/a{}", "\u{301}".repeat(500));
        assert_eq!(
            caption(Metric::Path, &oversized).as_deref(),
            Some("region/…")
        );
        for data in ["return 42", "private.groovy"] {
            assert!(caption(Metric::Script, data).is_none());
        }
    }

    #[gpui::test]
    fn overlay_caption_follows_equal_range_rotation_and_successful_edits(cx: &mut TestAppContext) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("world");
        mca_selector::fixture::generate(&path, 1, false).unwrap();
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut s = Studio::empty(None, win, cx);
            s.world = Some(Arc::new(World::open(&path).unwrap()));
            s.camera.scale = viewport::TERRAIN_SCALE / 2.;
            s.install_metric(Metric::Blocks);
            assert_eq!(s.map.applied_caption.as_deref(), Some("stone"));
            for name in ["diamond_ore", "gold_ore"] {
                s.map.data = name.into();
                s.map.remember().unwrap();
            }
            s
        });
        for name in ["diamond_ore", "gold_ore"] {
            cx.simulate_keystrokes("o");
            view.read_with(cx, |s, _| {
                assert!(!s.map.open && s.map.active);
                assert_eq!(s.map.applied_caption.as_deref(), Some(name));
                assert!(s.status.ends_with(name));
            });
        }
        cx.run_until_parked();
        view.update(cx, |s, cx| {
            let scroll = s.panel_scroll(ScrollPanel::Selection);
            scroll.set_offset(point(px(0.), -scroll.max_offset().y));
            cx.notify();
        });
        cx.run_until_parked();
        let ramp = RAMP.get().expect("visible block count scale");
        // Click the caption above the ramp, away from the color scale itself.
        cx.simulate_click(
            point(ramp.center().x, ramp.top() - px(9.)),
            Default::default(),
        );
        view.update(cx, |s, _| {
            assert!(s.map.open && s.map.section == map_controls::Section::Overlay);
            s.map.data = "diamond_ore".into();
            assert_eq!(s.map.applied_caption.as_deref(), Some("gold_ore"));
            assert!(s.map.update_preset(1).is_err());
            assert_eq!(s.map.applied_caption.as_deref(), Some("gold_ore"));
            s.map.data = "coal_ore".into();
            s.map.update_preset(1).unwrap();
            assert_eq!(s.map.applied_caption.as_deref(), Some("coal_ore"));

            s.install_metric(Metric::Path);
            assert_eq!(
                s.map.applied_caption.as_deref(),
                Some("region/sections.size")
            );
            s.map.data = "poi/Sections/1/Records.size".into();
            s.control(Control::Apply);
            s.map.data = "region/".into();
            s.control(Control::Apply);
            assert!(s.error);
            assert_eq!(
                s.map.applied_caption.as_deref(),
                Some("poi/Sections/1/Records.size")
            );
            s.install_metric(Metric::Script);
            assert!(s.map.applied_caption.is_none());
        });
    }

    #[gpui::test]
    fn sidebar_scale_opens_overlay_settings_without_changing_the_map(
        cx: &mut gpui::TestAppContext,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("copy");
        mca_selector::fixture::generate(&path, 1, false).unwrap();
        let world = Arc::new(World::open(&path).unwrap());
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut s = Studio::empty(None, window, cx);
            s.world = Some(world.clone());
            s.map.active = true;
            s.hover = Some(MapHover::at((1, 0), (1.5, 0.5)));
            s.images.insert(
                Region(0, 0),
                jobs::Image {
                    stride: 1,
                    unreadable: None,
                    markers: None,
                    image: Arc::new(RenderImage::new([::image::Frame::new(
                        ::image::RgbaImage::new(1, 1),
                    )])),
                    values: Some(Box::new([193; 1024])),
                },
            );
            s
        });
        cx.run_until_parked();
        view.update(cx, |s, cx| {
            assert_eq!(s.overlay_sample(false), Some(193));
            assert_eq!(s.overlay_sample(true), None);
            s.hover = Some(MapHover::at((-1, 0), (-0.5, 0.5)));
            assert_eq!(s.overlay_sample(false), None);
            let scroll = s.panel_scroll(ScrollPanel::Selection);
            scroll.set_offset(point(px(0.), -scroll.max_offset().y));
            cx.notify();
        });
        cx.run_until_parked();
        let scale = RAMP.get().expect("visible scale");
        cx.simulate_click(scale.center(), Default::default());
        cx.run_until_parked();
        view.read_with(cx, |s, _| {
            assert!(s.map.open && s.map.section == map_controls::Section::Overlay);
            assert!(s.map.active && s.map.overlay.metric == Metric::InhabitedTime);
            assert!(Arc::ptr_eq(s.world.as_ref().unwrap(), &world));
            assert_eq!(s.images.len(), 1);
            assert!(s.undo.is_empty());
        });
    }
}
