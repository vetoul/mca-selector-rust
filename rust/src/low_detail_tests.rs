//! Compare low-detail colors across map zoom levels on a hidden Windows GPU window.
use super::*;
use mca_selector::selection::Mask;
use viewport::Backdrop;

// The left tile has a vacant western half and a fully occupied eastern half.
// The right tile is full. Compare samples well inside each band so DPI scaling
// and linear filtering on the boundaries cannot affect the result.
#[test]
#[ignore = "requires Windows and a GPU for native GPUI frame readback"]
fn low_detail_colors_follow_opacity_across_zoom_levels() -> Result<()> {
    compact_window("MCA_SELECTOR_DETAIL_FRAMES", |cx, handle, output| {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("Isles");
        mca_selector::fixture::generate(&path, 1, false)?;
        let mut world = World::open(&path)?;
        let half = Mask([0xffff0000ffff0000; 16]);
        world.regions.insert(Region(-1, 0), half);
        world.count += u64::from(half.len());
        cx.update_window(handle, |root, win, cx| -> Result<()> {
            let studio = root.downcast::<Studio>().unwrap();
            studio.update(cx, |s, _| {
                s.accept_index(Arc::new(world));
                s.status = "World ready".into();
                s.grid = Grid::both(false);
                s.camera.x = 0.;
                s.camera.z = 16.;
                s.map.style.level = 1;
                s.map.style.show_missing = false;
                s.map.open = true;
                s.map.section = map_controls::Section::Style;
            });
            win.draw(cx).clear(cx);
            check_frames(&studio, win, cx, output.as_deref())?;
            check_selection(&studio, win, cx)?;
            check_swatch(&studio, win, cx, output.as_deref())?;
            Ok(())
        })??;
        Ok(())
    })
}

fn check_frames(
    studio: &Entity<Studio>,
    win: &mut Window,
    cx: &mut App,
    output: Option<&std::path::Path>,
) -> Result<()> {
    let mut frames = 0;
    for background in [Backdrop::Black, Backdrop::White] {
        for scale in [0.25, 0.5, 1., 2., 6.] {
            let mut opaque = None;
            for (text, alpha) in [
                ("#D46028", 255),
                ("#D46028ff", 255),
                ("#D4602880", 128),
                ("#D4602800", 0),
                ("#D4602840", 64),
            ] {
                studio.update(cx, |s, cx| {
                    s.camera.scale = scale;
                    s.map.style.background = background;
                    s.act(Action::Edit(Field::MapColor), win, cx);
                    s.replace_text_in_range(None, text, win, cx);
                    s.key(&key("enter"), win, cx);
                });
                win.draw(cx).clear(cx);
                let s = studio.read(cx);
                ensure!(s.map.style.color == text && s.editing.is_none());
                ensure!(s.pending.is_empty() && s.ready_tiles == 2);
                let frame = win.render_to_image()?;
                let center = s.bounds.get().center();
                let sample = |x: f32| {
                    let dpi = win.scale_factor();
                    let col = (f32::from(center.x) + x * scale as f32) * dpi;
                    let row = f32::from(center.y) * dpi;
                    frame.get_pixel(col as u32, row as u32).0
                };
                let [hole, part, full] = [-24., -8., 8.].map(sample);
                let bg = background.colors()[0] as u8;
                ensure!(
                    hole == [bg, bg, bg, 255],
                    "Unexpected background {hole:?} at {scale}"
                );
                if let Some(dir) = output {
                    frame.save(dir.join(format!("frame-{frames:02}.png")))?;
                }
                for (i, channel) in [0xd4u32, 0x60, 0x28].into_iter().enumerate() {
                    let expected =
                        ((channel * alpha + u32::from(bg) * (255 - alpha) + 127) / 255) as u8;
                    ensure!(
                        full[i].abs_diff(expected) <= 2 && part[i].abs_diff(expected) <= 2,
                        "Scale {scale}, {text} on {bg}, channel {i} expected {expected}, got {part:?} and {full:?}"
                    );
                }
                if alpha == 255 {
                    ensure!(opaque.get_or_insert((part, full)) == &(part, full));
                }
                frames += 1;
            }
        }
    }
    println!("Checked {frames} low-detail frames with full, partial and empty areas");
    Ok(())
}

fn check_selection(studio: &Entity<Studio>, win: &mut Window, cx: &mut App) -> Result<()> {
    studio.update(cx, |s, _| {
        s.map.style.color = "#D4602800".into();
        s.map.style.background = Backdrop::Black;
    });
    win.draw(cx).clear(cx);
    let center = studio.read(cx).bounds.get().center();
    let button = MouseButton::Left;
    let at = |x: i32| center + point(px((x as f32 + 0.5) * 6.), px(3.));
    // Finish with a fast drag across the hole and the region boundary.
    // Only the button-up event carries the far endpoint.
    for (start, end, count, edits) in [
        (-24, -24, 0, 0),
        (-8, -8, 1, 1),
        (8, 8, 2, 2),
        (-24, 8, 25, 3),
    ] {
        let down = MouseDownEvent {
            button,
            position: at(start),
            click_count: 1,
            ..Default::default()
        };
        let up = MouseUpEvent {
            button,
            position: at(end),
            click_count: 1,
            ..Default::default()
        };
        win.dispatch_event(down.to_platform_input(), cx);
        win.draw(cx).clear(cx);
        win.dispatch_event(up.to_platform_input(), cx);
        win.draw(cx).clear(cx);
        let s = studio.read(cx);
        ensure!(s.count == count && s.selected.contains(end, 16) == (count != 0));
        ensure!(!s.selected.contains(-24, 16));
        ensure!(s.undo.len() == edits && s.pending.is_empty());
    }
    println!("Clicks and a cross-region drag on transparent headers skipped the hole");
    Ok(())
}

fn check_swatch(
    studio: &Entity<Studio>,
    win: &mut Window,
    cx: &mut App,
    output: Option<&std::path::Path>,
) -> Result<()> {
    for (i, lang) in crate::language::LANGUAGES.iter().enumerate() {
        studio.update(cx, |s, cx| {
            ui_language::set(i);
            s.map.style.background = Backdrop::Checks;
            s.act(Action::Edit(Field::MapColor), win, cx);
            s.replace_text_in_range(None, "#D4602880", win, cx);
        });
        win.draw(cx).clear(cx);
        let panel = studio.read(cx).panel_scroll(ScrollPanel::View).clone();
        panel.set_offset(point(px(0.), -panel.max_offset().y * 0.5));
        win.draw(cx).clear(cx);
        let text = studio
            .update(cx, |s, cx| {
                s.bounds_for_range(0..9, Bounds::default(), win, cx)
            })
            .unwrap();
        ensure!(
            panel.max_offset().x == px(0.)
                && text.size.width >= px(60.)
                && text.top() >= panel.bounds().top()
                && text.bottom() <= panel.bounds().bottom(),
            "Clipped low-detail color in {} at {text:?} in {:?}",
            lang.code,
            panel.bounds()
        );
        studio.update(cx, |s, cx| s.key(&key("enter"), win, cx));
        win.draw(cx).clear(cx);
        ensure!(studio.read(cx).map.style.color == "#D4602880");
        if let Some(dir) = output {
            win.render_to_image()?
                .save(dir.join(format!("style-{}.png", lang.code)))?;
        }
    }
    println!(
        "Checked low-detail color entry in all {} languages",
        crate::language::LANGUAGES.len()
    );
    Ok(())
}
