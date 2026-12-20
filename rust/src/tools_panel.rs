use super::*;

impl Studio {
    pub(super) fn tool_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let divider = || div().h(px(1.)).bg(rgb(EDGE)).my_1();
        let hint = |text: String| div().text_size(px(12.)).text_color(rgb(MUTED)).child(text);
        let fields = if self.editing && !self.replace {
            format!("{}│", self.tools.fields)
        } else {
            self.tools.fields.clone()
        };
        div()
            .id("tools")
            .overflow_y_scroll()
            .h_full()
            .w(px(272.))
            .flex_none()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .p_4()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .child(
                        row()
                            .child(label("WORLD TOOLS"))
                            .child(div().flex_1())
                            .child(button(cx, "Back", Action::Tools, false)),
                    )
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{} selected", formatted(self.count))),
                    )
                    .child(hint(
                        "Edits are saved to a new world folder. Keep the source worlds closed."
                            .into(),
                    ))
                    .child(divider())
                    .child(label("COPY AND IMPORT"))
                    .child(
                        row()
                            .child(button(cx, "Copy chunks", Action::Copy, false))
                            .child(button(
                                cx,
                                "Import folder",
                                Action::Job(Command::Source),
                                false,
                            )),
                    )
                    .when_some(self.tools.clipboard.as_ref(), |d, c| {
                        let name = c
                            .world
                            .base
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy();
                        d.child(
                            div()
                                .text_size(px(13.))
                                .truncate()
                                .text_color(rgb(ACCENT))
                                .child(format!("{}   ·   {} chunks", name, formatted(c.count))),
                        )
                        .when(self.tools.offset.is_none(), |d| {
                            d.child(button(cx, "Place on map", Action::Paste, true))
                        })
                    })
                    .when_some(self.tools.offset, |d, (x, z)| {
                        d.child(
                            div()
                                .text_color(rgb(0xffce77))
                                .font_family("Consolas")
                                .child(format!("Offset   X {x:+}    Z {z:+}")),
                        )
                        .child(hint(
                            "Drag the gold preview. Use arrow keys to move one chunk at a time."
                                .into(),
                        ))
                        .child(
                            row()
                                .child(button(cx, "Reset offset", Action::Original, false))
                                .child(button(
                                    cx,
                                    "Overwrite",
                                    Action::Overwrite,
                                    self.tools.overwrite,
                                )),
                        )
                        .when(self.count > 0, |d| {
                            d.child(button(
                                cx,
                                "Limit to selection",
                                Action::LimitPaste,
                                self.tools.limit,
                            ))
                        })
                        .child(hint(
                            if self.tools.overwrite {
                                "Existing chunks will be replaced."
                            } else {
                                "Only empty locations will be filled."
                            }
                            .into(),
                        ))
                        .child(
                            row()
                                .child(button(cx, "Save import", Action::Job(Command::Paste), true))
                                .child(button(cx, "Cancel", Action::CancelPaste, false)),
                        )
                    })
                    .child(divider())
                    .child(label("CHANGE CHUNK DATA"))
                    .child(hint("Enter field=value pairs, separated by commas.".into()))
                    .child(
                        div()
                            .id("fields")
                            .on_click(
                                cx.listener(|this, _, win, cx| this.act(Action::Edit, win, cx)),
                            )
                            .cursor_text()
                            .px_2()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(BASE))
                            .border_1()
                            .border_color(rgb(if self.editing { ACCENT } else { EDGE }))
                            .font_family("Consolas")
                            .text_size(px(13.))
                            .child(
                                div()
                                    .truncate()
                                    .when(self.editing && self.replace, |d| d.bg(rgb(0x265f69)))
                                    .child(fields),
                            ),
                    )
                    .child(button(
                        cx,
                        "Create missing fields",
                        Action::Force,
                        self.tools.force,
                    ))
                    .child(button(
                        cx,
                        "Save edited copy",
                        Action::Job(Command::Change),
                        false,
                    ))
                    .child(divider())
                    .child(label("WORLD COPIES"))
                    .child(button(
                        cx,
                        "Swap two selected chunks",
                        Action::Job(Command::Swap),
                        false,
                    ))
                    .child(button(
                        cx,
                        "Compact world",
                        Action::Job(Command::Compact),
                        false,
                    )),
            )
    }
}
