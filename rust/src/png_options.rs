//! Measure selection bounds off the UI thread. Dimensions and export use the
//! same chunk grid, including transparent margins from a positive CSV.
use super::*;
use mca_selector::tiles::{PngBounds, PngScale};

pub(super) struct Options {
    bounds: PngBounds,
    pub(super) scale: PngScale,
}

impl Options {
    pub(super) fn select(&mut self, scale: PngScale) {
        if self.bounds.fits(scale) {
            self.scale = scale;
        }
    }

    fn step(&mut self, next: bool) {
        let index = PngScale::ALL.iter().position(|s| *s == self.scale).unwrap();
        let index = if next {
            (index + 1).min(PngScale::ALL.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        self.select(PngScale::ALL[index]);
    }

    pub(super) fn panel(&self, cx: &mut Context<Studio>) -> impl IntoElement + use<> {
        let (width, height) = self.bounds.dimensions(self.scale);
        let mut panel = div()
            .w(px(panel_width()))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .gap_2()
            .p_4()
            .child(label("Save PNG"))
            .child(
                div()
                    .text_size(px(19.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!(
                        "{} × {} px",
                        formatted(width as u64),
                        formatted(height as u64)
                    )),
            )
            .child(div().mt_2().child(label("Blocks per pixel")));
        for scale in PngScale::ALL {
            let selected = self.scale == scale;
            let fits = self.bounds.fits(scale);
            let (w, h) = self.bounds.dimensions(scale);
            let note = if fits {
                format!("{} × {}", formatted(w as u64), formatted(h as u64))
            } else {
                tr("Too large").to_owned()
            };
            let option = row()
                .id(("png-scale", scale.blocks()))
                .flex_none()
                .h(px(44.))
                .rounded_md()
                .px_3()
                .border_1()
                .border_color(rgb(if selected { ACCENT } else { EDGE }))
                .bg(rgb(if selected { 0x1f3c40 } else { 0x222f3d }))
                .when(fits, |d| {
                    d.cursor_pointer().hover(|d| d.bg(rgb(0x324657))).on_click(
                        cx.listener(move |s, _, win, cx| s.act(Action::PngScale(scale), win, cx)),
                    )
                })
                .when(!fits, |d| d.opacity(0.6))
                .child(
                    div()
                        .text_color(rgb(if selected { ACCENT } else { FG }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(scale.blocks().to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_right()
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .child(note),
                );
            panel = panel.child(option);
        }
        panel
            .child(div().flex_1())
            .child(button(
                cx,
                "Save PNG",
                Action::Job(Command::Image(self.scale)),
                true,
            ))
            .child(button(cx, "Cancel", Action::ClosePng, false))
    }
}

impl Studio {
    pub(super) fn prepare_png(&mut self) {
        if self.busy {
            return;
        }
        let Some(world) = &self.world else { return };
        if self.count == 0 {
            self.error = true;
            self.status = "Select chunks on the map first".into();
            return;
        }
        let world = world.clone();
        let selection = self.selected.clone();
        self.start("Save PNG", move || {
            let bounds = PngBounds::measure(&world, &selection)?;
            Ok(Update::PngSize(selection, bounds))
        });
    }

    pub(super) fn accept_png_size(&mut self, selection: &Arc<Selection>, bounds: PngBounds) {
        if !Arc::ptr_eq(selection, &self.selected) {
            self.status = "Selection changed while loading. Kept the current selection.".into();
            return;
        }
        let Some(scale) = PngScale::ALL.into_iter().find(|s| bounds.fits(*s)) else {
            self.error = true;
            self.status = "Select a smaller area for PNG export".into();
            return;
        };
        self.release_panel_input();
        self.png = Some(Options { bounds, scale });
        self.status = "Save PNG".into();
    }

    pub(super) fn png_key(&mut self, key: &Keystroke, win: &mut Window, cx: &mut Context<Self>) {
        let Some(options) = &mut self.png else { return };
        match key.key.as_str() {
            "escape" => self.act(Action::ClosePng, win, cx),
            "up" | "left" => options.step(false),
            "down" | "right" => options.step(true),
            "enter" => {
                let scale = options.scale;
                self.act(Action::Job(Command::Image(scale)), win, cx);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepare(s: &mut Studio, width: i32, cx: &mut Context<Studio>) {
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        selection.set(width - 1, 0, true);
        s.change(selection);
        let bounds = PngBounds::measure(s.world.as_ref().unwrap(), &s.selected).unwrap();
        s.inbox.push_back(Message::Job(Ok(Update::PngSize(
            s.selected.clone(),
            bounds,
        ))));
        s.poll(cx);
    }

    #[gpui::test]
    fn invalid_resolutions_and_old_buttons_cannot_start_a_save(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let world = Arc::new(World::open(temp.path()).unwrap());
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut s = Studio::empty(None, win, cx);
            s.world = Some(world);
            prepare(&mut s, 32_001, cx);
            s
        });
        let scale = |cx: &mut VisualTestContext| {
            view.read_with(cx, |s, _| s.png.as_ref().unwrap().scale.blocks())
        };
        assert_eq!(scale(cx), 2);
        cx.simulate_keystrokes("up");
        assert_eq!(scale(cx), 2);
        cx.simulate_keystrokes("down right");
        assert_eq!(scale(cx), 8);
        cx.simulate_keystrokes("escape");
        view.update_in(cx, |s, win, cx| {
            assert!(s.png.is_none() && !s.busy);
            prepare(s, 32, cx);
            assert_eq!(s.png.as_ref().unwrap().scale, PngScale::FULL);
            let previous = s.selected.clone();
            let bounds = PngBounds::measure(s.world.as_ref().unwrap(), &previous).unwrap();
            s.change(Selection::default());
            s.accept_png_size(&previous, bounds);
            s.act(Action::Job(Command::Image(PngScale::FULL)), win, cx);
            assert!(s.png.is_none() && !s.busy && s.writing.is_none());
            prepare(s, 262_145, cx);
            assert!(s.error && s.png.is_none());
        });
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires Windows and a GPU for native GPUI frame readback"]
    fn compact_png_options_in_every_language() -> anyhow::Result<()> {
        use anyhow::ensure;
        compact_layout::compact_async("MCA_SELECTOR_PNG_FRAMES", async |cx, handle, output| {
            let dir = tempfile::tempdir()?;
            std::fs::create_dir(dir.path().join("region"))?;
            let mut world = World::open(dir.path())?;
            world
                .regions
                .insert(Region(0, 0), mca_selector::selection::Mask::FULL);
            world.count = 1024;
            let world = Arc::new(world);
            for (i, lang) in crate::language::LANGUAGES.iter().enumerate() {
                cx.update_window(handle, |root, window, cx| -> anyhow::Result<()> {
                    let studio = root.downcast::<Studio>().unwrap();
                    studio.update(cx, |s, cx| {
                        ui_language::set(i);
                        s.world = Some(world.clone());
                        s.camera.scale = viewport::TERRAIN_SCALE / 2.;
                        prepare(s, 65537, cx);
                    });
                    window.draw(cx).clear(cx);
                    let selection = studio.read(cx).selected.clone();
                    for (key, scale) in
                        [("ctrl-l", 8), ("ctrl-right", 8), ("right", 16), ("left", 8)]
                    {
                        window.dispatch_keystroke(Keystroke::parse(key)?, cx);
                        let s = studio.read(cx);
                        ensure!(Arc::ptr_eq(&selection, &s.selected));
                        ensure!(s.png.as_ref().is_some_and(|p| p.scale.blocks() == scale));
                    }
                    window.draw(cx).clear(cx);
                    window.draw(cx).clear(cx);
                    for label in [
                        "Blocks per pixel",
                        "Too large",
                        "Select a smaller area for PNG export",
                    ] {
                        ensure!((i == 0) == (tr(label) == label), "{} {label}", lang.code);
                    }
                    let frame = window.render_to_image()?;
                    if let Some(dir) = &output {
                        frame.save(dir.join(format!("{}.png", lang.code)))?;
                    }
                    window.dispatch_keystroke(Keystroke::parse("escape")?, cx);
                    ensure!(studio.read(cx).png.is_none());
                    Ok(())
                })??;
            }
            Ok(())
        })
    }
}
