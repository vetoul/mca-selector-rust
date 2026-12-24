//! Editing and cycling custom overlays in the view panel.
use super::*;
use mca_selector::overlay::Metric;

const PAGE: usize = 4;
impl Studio {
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
                p.child(label("HUES  ·  0 – 1")).child(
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
        let page = self.map.preset_page.min(last);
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
        for (i, p) in list.iter().enumerate().skip(page * PAGE).take(PAGE) {
            let current = self.map.active && p.matches(&self.map.overlay, &self.map.data);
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
        }
        panel.child(div().text_size(px(12.)).text_color(rgb(MUTED)).child(tr(
            "N cycles enabled types. O cycles ranges. Save view defaults to keep presets.",
        )))
    }

    pub(super) fn reveal_preset(&mut self) {
        if let Some(i) = self
            .map
            .presets
            .iter()
            .position(|p| p.matches(&self.map.overlay, &self.map.data))
        {
            self.map.preset_page = i / PAGE;
        }
    }
}
