use super::*;
use mca_selector::changes::fields;

impl Studio {
    pub(super) fn tool_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let divider = || div().h(px(1.)).bg(rgb(EDGE)).my_1();
        let hint = |text: &'static str| {
            div()
                .text_size(px(12.))
                .text_color(rgb(MUTED))
                .child(tr(text))
        };
        let transfers = div().flex().flex_col().gap(px(6.));
        #[cfg(windows)]
        let transfers = transfers
            .child(
                row()
                    .flex_wrap()
                    .child(button(cx, "Copy for Java", Action::CopyJava, false))
                    .child(button(cx, "Paste from Java", Action::PasteJava, false)),
            )
            .child(hint(
                "Java 2.9 copies include the source path. Choose the source folder when pasting.",
            ));
        let body =
            div().p_4().child(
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
                            .child(format!("{}   {}", formatted(self.count), tr("selected"))),
                    )
                    .child(hint(
                        "Edits are saved to a new world folder. Keep the source worlds closed.",
                    ))
                    .child(divider())
                    .child(button(
                        cx,
                        "Edit chunk NBT",
                        Action::Tag(Tool::Open),
                        self.count == 1,
                    ))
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
                    .child(transfers)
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
                                .child(format!(
                                    "{}   ·   {} {}",
                                    name,
                                    formatted(c.count),
                                    tr(if c.count == 1 { "chunk" } else { "chunks" })
                                )),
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
                                .child(format!("{}   X {x:+}    Z {z:+}", tr("Offset"))),
                        )
                        .child(hint(
                            "Drag the gold preview. Use arrow keys to move one chunk at a time.",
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
                        .child(
                            row()
                                .child(button(cx, "Y −", Action::Vertical(-1), false))
                                .child(div().flex_1().text_center().text_size(px(12.)).child(
                                    format!("{:+} {}", self.tools.vertical * 16, tr("blocks")),
                                ))
                                .child(button(cx, "Y +", Action::Vertical(1), false)),
                        )
                        .child(label("SOURCE SECTIONS"))
                        .child(self.entry(cx, Field::Sections))
                        .child(hint("Use : for all sections or a range such as -4:3,6."))
                        .child(hint(if self.tools.overwrite {
                            "Existing chunks will be replaced."
                        } else {
                            "Only empty locations will be filled."
                        }))
                        .child(
                            row()
                                .child(button(cx, "Save import", Action::Job(Command::Paste), true))
                                .child(button(cx, "Cancel", Action::CancelPaste, false)),
                        )
                    })
                    .child(divider())
                    .child(label("CHANGE CHUNK DATA"))
                    .child(hint("Enter field=value pairs, separated by commas."))
                    .child(self.entry(cx, Field::Changes))
                    .when(fields::blend_notice(&self.tools.fields), |d| {
                        d.child(hint(fields::BLEND_NOTICE).text_color(rgb(0xf4c766)))
                    })
                    .when(self.tools.offset.is_none(), |d| {
                        d.child(button(
                            cx,
                            "Edit fields",
                            Action::Fields(field_editor::Edit::Open),
                            false,
                        ))
                    })
                    .child(button(
                        cx,
                        "Load change script…",
                        Action::Script(ScriptTarget::Change),
                        false,
                    ))
                    .child(button(
                        cx,
                        "Create missing fields",
                        Action::Force,
                        self.tools.force,
                    ))
                    .child(label("Save edited copy"))
                    .children(
                        [ChangeScope::Selected, ChangeScope::Dimension].map(|scope| {
                            button(
                                cx,
                                scope.label(),
                                Action::Job(Command::Change(scope)),
                                matches!(scope, ChangeScope::Selected) && self.count > 0,
                            )
                        }),
                    )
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
                        if self.count == 0 {
                            "Compact world"
                        } else {
                            "Compact selected regions"
                        },
                        Action::Job(Command::Compact),
                        false,
                    )),
            );
        div()
            .flex()
            .flex_col()
            .h_full()
            .w(px(panel_width()))
            .flex_none()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .child(self.scroll_panel(ScrollPanel::Tools, body, cx))
    }
}
