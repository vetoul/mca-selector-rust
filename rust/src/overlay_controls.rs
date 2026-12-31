//! Editing and cycling custom overlays in the view panel.
use super::*;
use field_search::Target;
use mca_selector::overlay::{Metric, Overlay};

#[cfg(test)]
thread_local! {
    pub(super) static FLIP_BUTTON: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
    pub(super) static UPDATE_BUTTON: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
    pub(super) static METRIC_BUTTON: Cell<Option<Bounds<Pixels>>> = const { Cell::new(None) };
}

const PAGE: usize = 4;
impl Studio {
    // The lookup belongs to its text input. Closing the view, clicking a
    // different panel or switching worlds cannot leave a hidden picker open.
    pub(super) fn overlay_search(&self) -> Option<Target> {
        match self.editing.as_ref()?.field {
            Field::Find(target) if target.overlay() => Some(target),
            _ => None,
        }
    }

    pub(super) fn overlay_panel_visible(&self) -> bool {
        self.map.open
            && self.map.section == map_controls::Section::Overlay
            && self.sidebar == Sidebar::Main
            && self.world.is_some()
            && self.png.is_none()
            && self.dimension_picker.is_none()
            && self.color_picker.is_none()
    }

    pub(super) fn stale_overlay_action(&self, action: Action) -> bool {
        let current = self.overlay_search();
        let visible = self.overlay_panel_visible();
        let allowed = |t| match t {
            Target::OverlayMetric => true,
            Target::OverlayBlock | Target::OverlayAdd => self.map.overlay.metric == Metric::Blocks,
            _ => false,
        };
        match action {
            Action::Map(Control::FlipHues) | Action::Edit(Field::Hue(_)) => {
                !visible || current.is_some() || self.map.hues.is_none()
            }
            Action::Map(Control::Hues | Control::Page(_) | Control::Remember) => {
                !visible || current.is_some()
            }
            Action::Map(
                Control::Choose(i)
                | Control::Toggle(i)
                | Control::Remove(i)
                | Control::UpdatePreset(i),
            ) => {
                !visible
                    || current.is_some()
                    || i >= self.map.presets.len()
                    || i / PAGE != self.preset_page()
                    || (matches!(action, Action::Map(Control::UpdatePreset(_)))
                        && !self.map.editing_preset(i))
            }
            Action::Map(Control::FindOverlay(target)) => {
                !visible || current.is_some() || !allowed(target)
            }
            Action::Map(Control::PickOverlay(target, _)) => {
                !visible || current != Some(target) || !allowed(target)
            }
            Action::Edit(Field::Find(target)) if target.overlay() => current != Some(target),
            Action::Map(Control::Panel | Control::Section(_)) => false,
            Action::Map(_) | Action::Edit(Field::OverlayData | Field::Low | Field::High) => {
                current.is_some()
            }
            _ => false,
        }
    }

    pub(super) fn install_metric(&mut self, metric: Metric) {
        let overlay = Overlay::preset(metric).with_smoothing(self.map.overlay.smooth);
        let data = metric.default_data().unwrap_or_default().into();
        self.status = format!(
            "{}   ·   {}",
            tr("Overlay"),
            ui_language::metric_label(metric)
        );
        self.map.install(overlay, data);
    }

    pub(super) fn pick_overlay_block(&mut self, target: Target, name: &str) {
        let append = target == Target::OverlayAdd;
        if let Some((span, text)) = target.replacement(&self.map.data, name, append)
            && let Err(error) = self.insert_choice(Field::OverlayData, span, &text)
        {
            self.view_error(error);
        }
    }

    pub(super) fn overlay_metric_control(&self, cx: &mut Context<Self>) -> Div {
        let picker = Action::Map(Control::FindOverlay(Target::OverlayMetric));
        let control = row()
            .child(
                row()
                    .id("overlay-metric")
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .px_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(EDGE))
                    .bg(rgb(BASE))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x273443)))
                    .on_click(cx.listener(move |s, _, win, cx| s.act(picker, win, cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_size(px(13.))
                            .child(ui_language::metric_label(self.map.overlay.metric)),
                    )
                    .child(div().text_color(rgb(ACCENT)).child("▾")),
            )
            .child(button(cx, "Next", Action::Map(Control::Cycle), false));
        #[cfg(test)]
        let control = control.on_children_prepainted(|buttons, _, _| {
            METRIC_BUTTON.set(buttons.first().copied());
        });
        control
    }

    pub(super) fn overlay_block_controls(&self, cx: &mut Context<Self>) -> Div {
        let data = self.map.data.trim_end();
        let label = if data.contains(',') && !data.ends_with(',') {
            "Replace last"
        } else {
            "Choose block"
        };
        row()
            .flex_wrap()
            .child(button(
                cx,
                label,
                Action::Map(Control::FindOverlay(Target::OverlayBlock)),
                false,
            ))
            .when(!data.is_empty() && !data.ends_with(','), |row| {
                row.child(button(
                    cx,
                    "Add",
                    Action::Map(Control::FindOverlay(Target::OverlayAdd)),
                    false,
                ))
            })
    }

    pub(super) fn hue_panel(&self, cx: &mut Context<Self>) -> Div {
        let enabled = self.map.hues.is_some();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                row()
                    .child(button(
                        cx,
                        "Smooth overlay",
                        Action::Map(Control::Smooth),
                        self.map.overlay.smooth,
                    ))
                    .child(button(cx, "Hues", Action::Map(Control::Hues), enabled)),
            )
            .when(enabled, |p| {
                let header = row()
                    .flex_wrap()
                    .justify_between()
                    .child(label("HUES  ·  0 – 1"))
                    .child(button(
                        cx,
                        "Flip gradient",
                        Action::Map(Control::FlipHues),
                        false,
                    ));
                #[cfg(test)]
                let header = header.on_children_prepainted(|buttons, _, _| {
                    FLIP_BUTTON.set(buttons.last().copied());
                });
                p.child(header).child(self.gradient_track(cx)).child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.entry(cx, Field::Hue(0))),
                        )
                        .child(div().text_color(rgb(MUTED)).child("→"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(self.entry(cx, Field::Hue(1))),
                        ),
                )
            })
    }

    fn preset_page(&self) -> usize {
        self.map
            .preset_page
            .min(self.map.presets.len().saturating_sub(1) / PAGE)
    }

    pub(super) fn preset_panel(&self, cx: &mut Context<Self>) -> Div {
        let list = &self.map.presets;
        let mut panel = div().flex().flex_col().gap_2();
        if self.map.overlay.metric != Metric::Script {
            panel = panel.child(
                row()
                    .child(button(
                        cx,
                        "Add preset",
                        Action::Map(Control::Remember),
                        false,
                    ))
                    .when(self.map.active && self.map.next_range().is_some(), |d| {
                        d.child(button(cx, "Next  ·  O", Action::Map(Control::Range), false))
                    }),
            );
        }
        if list.is_empty() {
            return panel;
        }
        let last = (list.len() - 1) / PAGE;
        let page = self.preset_page();
        panel = panel.child(
            row()
                .child(label("OVERLAY PRESETS"))
                .child(div().flex_1())
                .when(last > 0, |d| {
                    d.child(button(
                        cx,
                        "‹",
                        Action::Map(Control::Page(if page == 0 { last } else { page - 1 })),
                        false,
                    ))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(MUTED))
                            .child(format!("{}/{}", page + 1, last + 1)),
                    )
                    .child(button(
                        cx,
                        "›",
                        Action::Map(Control::Page((page + 1) % (last + 1))),
                        false,
                    ))
                }),
        );
        let cursor = self.map.preset_cursor();
        for (i, p) in list.iter().enumerate().skip(page * PAGE).take(PAGE) {
            let selected = self.map.editing_preset(i);
            let current = selected || (self.map.active && cursor == Some(i));
            let caption = if p.data.is_empty() {
                ui_language::metric_label(p.metric).to_string()
            } else {
                format!("{}  ·  {}", ui_language::metric_label(p.metric), p.data)
            };
            let range = format!("{} – {}", p.low, p.high);
            panel = panel.child(
                row()
                    .gap_1()
                    .child(
                        div()
                            .id(("enabled", i))
                            .size(px(26.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .rounded(px(5.))
                            .hover(|s| s.bg(rgb(EDGE)))
                            .on_click(cx.listener(move |this, _, win, cx| {
                                this.act(Action::Map(Control::Toggle(i)), win, cx)
                            }))
                            .child(
                                div()
                                    .size(px(13.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(rgb(if p.enabled { ACCENT } else { MUTED }))
                                    .bg(rgb(if p.enabled { ACCENT } else { BASE })),
                            ),
                    )
                    .child(
                        div()
                            .id(("preset", i))
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .px_2()
                            .py_1()
                            .cursor_pointer()
                            .rounded(px(5.))
                            .bg(rgb(if current { 0x224640 } else { BASE }))
                            .hover(|s| s.bg(rgb(0x304952)))
                            .on_click(cx.listener(move |this, _, win, cx| {
                                this.act(Action::Map(Control::Choose(i)), win, cx)
                            }))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(rgb(if current { ACCENT } else { FG }))
                                    .truncate()
                                    .child(caption),
                            )
                            .child(
                                div()
                                    .text_color(rgb(MUTED))
                                    .text_size(px(12.))
                                    .truncate()
                                    .child(range),
                            ),
                    )
                    .child(
                        div()
                            .id(("remove-preset", i))
                            .flex_none()
                            .size(px(26.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(5.))
                            .text_color(rgb(MUTED))
                            .cursor_pointer()
                            .hover(|s| s.text_color(rgb(0xffb9b5)).bg(rgb(0x522931)))
                            .on_click(cx.listener(move |this, _, win, cx| {
                                this.act(Action::Map(Control::Remove(i)), win, cx)
                            }))
                            .child("×"),
                    ),
            );
            if selected {
                let update = row().justify_center().child(button(
                    cx,
                    "Update preset",
                    Action::Map(Control::UpdatePreset(i)),
                    false,
                ));
                #[cfg(test)]
                let update = update.on_children_prepainted(|buttons, _, _| {
                    UPDATE_BUTTON.set(buttons.first().copied());
                });
                panel = panel.child(update);
            }
        }
        panel.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(tr(
            "N cycles enabled types. O cycles ranges. Save view defaults to keep presets.",
        )))
    }

    pub(super) fn reveal_preset(&mut self) {
        if let Some(i) = self.map.preset_cursor() {
            self.map.preset_page = i / PAGE;
        }
    }
}
