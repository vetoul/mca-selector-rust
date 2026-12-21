use super::*;

impl Studio {
    pub(super) fn sidebar(
        &self,
        regions: usize,
        total: u64,
        compact: bool,
        overlay_sample: Option<i64>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let world_name = self
            .world
            .as_ref()
            .and_then(|w| w.base.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| tr("No world open").into());
        let coverage = if total == 0 {
            0.
        } else {
            self.count as f32 / total as f32
        };

        let divider = || div().h(px(1.)).bg(rgb(EDGE)).when(!compact, |d| d.my_1());
        let dimension = |world: &mca_selector::world::World| {
            div()
                .truncate()
                .text_color(rgb(ACCENT))
                .text_size(px(12.))
                .child(world.dimensions[world.dimension].0.clone())
        };
        let gap = px(if compact { 6. } else { 8. });
        let summary = div()
            .flex()
            .flex_col()
            .flex_none()
            .px_4()
            .pt_2()
            .pb(gap)
            .gap(gap)
            .child(row().child(label("WORLD")).child(div().flex_1()).when_some(
                self.world.as_ref(),
                |d, w| {
                    if w.dimensions.len() == 1 {
                        d.child(dimension(w))
                    } else {
                        d.child(button(
                            cx,
                            "Switch dimension",
                            Action::Job(Command::Dimension),
                            false,
                        ))
                    }
                },
            ))
            .when_some(
                self.world.as_ref().filter(|w| w.dimensions.len() > 1),
                |d, w| d.child(dimension(w)),
            )
            .child(
                row()
                    .flex_none()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(19.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(world_name),
                    )
                    .when(
                        self.world
                            .as_deref()
                            .is_some_and(crate::input_paths::InputPaths::custom),
                        |row| {
                            row.child(
                                div()
                                    .id("custom-inputs")
                                    .cursor_pointer()
                                    .text_size(px(11.))
                                    .text_color(rgb(ACCENT))
                                    .rounded(px(4.))
                                    .bg(rgb(0x1a3a3b))
                                    .px_1()
                                    .py(px(3.))
                                    .hover(|item| item.bg(rgb(0x245258)))
                                    .on_click(cx.listener(|this, _, win, cx| {
                                        this.act(
                                            Action::Map(Control::Section(
                                                map_controls::Section::World,
                                            )),
                                            win,
                                            cx,
                                        )
                                    }))
                                    .child(tr("Custom paths")),
                            )
                        },
                    ),
            )
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .text_size(px(13.))
                    .child(format!(
                        "{} {}   ·   {} {}",
                        formatted(regions as u64),
                        tr(if regions == 1 { "region" } else { "regions" }),
                        formatted(total),
                        tr(if total == 1 { "chunk" } else { "chunks" })
                    )),
            )
            .child(divider())
            .child(
                row().child(label("SELECTION")).child(div().flex_1()).child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(ACCENT))
                        .child(ui_numbers::selected(self.count, total)),
                ),
            )
            .child(
                row()
                    .child(
                        div()
                            .text_size(px(28.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(formatted(self.count)),
                    )
                    .child(div().text_color(rgb(MUTED)).child(tr(if self.count == 1 {
                        "chunk"
                    } else {
                        "chunks"
                    }))),
            )
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .h(px(5.))
                    .rounded_full()
                    .bg(rgb(EDGE))
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(rgb(ACCENT))
                            .w(relative(coverage)),
                    ),
            );
        let settings = div()
            .flex()
            .flex_col()
            .px_4()
            .pb_2()
            .gap(gap)
            .child(
                row()
                    .gap(px(4.))
                    .flex_wrap()
                    .child(button(cx, "Invert", Action::Invert, false))
                    .child(button(cx, "Clear", Action::Clear, false))
                    .child(button(cx, "Undo", Action::Undo, false))
                    .child(button(cx, "Redo", Action::Redo, false)),
            )
            .child(label("APPLY FILTER OR CSV"))
            .children(
                [
                    [("Replace", Combine::Replace), ("Add", Combine::Add)],
                    [
                        ("Subtract", Combine::Subtract),
                        ("Intersect", Combine::Intersect),
                    ],
                ]
                .map(|pair| {
                    row().gap(px(5.)).children(pair.map(|(name, mode)| {
                        button(cx, name, Action::Combine(mode), self.filter.mode == mode)
                            .flex_1()
                            .h(px(28.))
                    }))
                }),
            )
            .child(
                row()
                    .gap(px(5.))
                    .child(
                        button(
                            cx,
                            "Load CSV",
                            Action::LoadSelection(self.filter.mode),
                            false,
                        )
                        .flex_1(),
                    )
                    .child(button(cx, "Save CSV", Action::Job(Command::Save), false).flex_1()),
            )
            .child(divider())
            .child(self.filter_controls(cx))
            .child(divider())
            .child(label("MAP LAYER"))
            .child(
                row()
                    .child(button(cx, "Terrain", Action::Heat(false), !self.map.active))
                    .child(button(
                        cx,
                        if self.map.overlay.metric == mca_selector::overlay::Metric::InhabitedTime {
                            "Activity"
                        } else {
                            self.map.overlay.metric.name()
                        },
                        Action::Heat(true),
                        self.map.active,
                    )),
            )
            .when(self.map.active, |panel| {
                panel.child(
                    overlay_scale::scale(&self.map.overlay, overlay_sample)
                        .id("overlay-scale")
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(EDGE)))
                        .on_click(cx.listener(|this, _, win, cx| {
                            this.act(
                                Action::Map(Control::Section(map_controls::Section::Overlay)),
                                win,
                                cx,
                            );
                        })),
                )
            })
            .child(
                row()
                    .child(button(
                        cx,
                        "Top",
                        Action::View(VerticalView::Surface),
                        matches!(self.display.view, VerticalView::Surface),
                    ))
                    .child(button(
                        cx,
                        "Layer",
                        Action::View(VerticalView::Layer(self.height)),
                        matches!(self.display.view, VerticalView::Layer(_)),
                    ))
                    .child(button(
                        cx,
                        "Caves",
                        Action::View(VerticalView::Caves(self.height)),
                        matches!(self.display.view, VerticalView::Caves(_)),
                    )),
            )
            .child(
                row()
                    .child(button(cx, "−16", Action::Height(-16), false))
                    .child(button(cx, "−1", Action::Height(-1), false))
                    .child(
                        div()
                            .flex_1()
                            .text_center()
                            .child(format!("Y {}", self.height)),
                    )
                    .child(button(cx, "+1", Action::Height(1), false))
                    .child(button(cx, "+16", Action::Height(16), false)),
            );
        let output = div()
            .flex_none()
            .border_t_1()
            .border_color(rgb(EDGE))
            .px_4()
            .py_2()
            .gap(px(6.))
            .flex()
            .flex_col()
            .child(
                row()
                    .flex_wrap()
                    .child(button(
                        cx,
                        "Export chunks",
                        Action::Job(Command::Export),
                        false,
                    ))
                    .child(button(cx, "Save PNG", Action::Job(Command::Image), false)),
            )
            .child(button(
                cx,
                "Save copy without selection",
                Action::Job(Command::Delete),
                false,
            ));
        div()
            .h_full()
            .w(px(panel_width()))
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .child(summary)
            .child(self.scroll_panel(ScrollPanel::Selection, settings, cx))
            .child(output)
    }
}
