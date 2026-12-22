use super::*;
use mca_selector::changes::fields;

pub(super) const COMMAND_WARNING: &str =
    "Moving chunks leaves commands inside command blocks unchanged.";

fn hint(text: &'static str) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(MUTED))
        .child(tr(text))
}

fn source(clip: &jobs::Clipboard) -> Div {
    let name = clip
        .world
        .base
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let unit = tr(if clip.count == 1 { "chunk" } else { "chunks" });
    div()
        .text_size(px(13.))
        .truncate()
        .text_color(rgb(ACCENT))
        .child(format!("{name}   ·   {} {unit}", formatted(clip.count)))
}

fn shell() -> Div {
    div()
        .flex()
        .flex_col()
        .h_full()
        .w(px(panel_width()))
        .flex_none()
        .bg(rgb(PANEL))
        .border_r_1()
        .border_color(rgb(EDGE))
}

impl Studio {
    pub(super) fn tool_panel(&self, cx: &mut Context<Self>) -> Div {
        if let Some(offset) = self.tools.offset {
            return self.placement_panel(offset, cx);
        }
        let divider = || div().h(px(1.)).bg(rgb(EDGE)).my_1();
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
        let body = div().p_4().child(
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
                    d.child(source(c))
                        .child(button(cx, "Place on map", Action::Paste, true))
                })
                .child(divider())
                .child(label("CHANGE CHUNK DATA"))
                .child(hint("Enter field=value pairs, separated by commas."))
                .child(self.entry(cx, Field::Changes))
                .when(fields::blend_notice(&self.tools.fields), |d| {
                    d.child(hint(fields::BLEND_NOTICE).text_color(rgb(0xf4c766)))
                })
                .child(button(
                    cx,
                    "Edit fields",
                    Action::Fields(field_editor::Edit::Open),
                    false,
                ))
                .child(self.script_controls(cx, ScriptTarget::Change))
                .child(setting(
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
                    "Swap with structure links",
                    Action::Job(Command::SwapLinked),
                    false,
                ))
                .child(hint(
                    "Also updates links in nearby chunks. Their blocks stay in place.",
                ))
                .child(divider())
                .child(button(
                    cx,
                    "Remove chunks and links",
                    Action::Job(Command::DeleteLinked),
                    false,
                ))
                .child(hint(
                    "Saves a copy without selected chunks or nearby structure links to them.",
                ))
                .child(divider())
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
        shell().child(self.scroll_panel(ScrollPanel::Tools, body, cx))
    }

    fn placement_panel(&self, (x, z): (i32, i32), cx: &mut Context<Self>) -> Div {
        let count = match self.placement_counts() {
            Some(Ok(n)) => formatted(n.affected(self.tools.overwrite)),
            Some(Err(_)) => tr("Outside world limits").to_owned(),
            None => "…".to_owned(),
        };
        let ready = self.can_import();
        let shifted = (x, z) != (0, 0) || self.tools.vertical != 0;
        let body = div().p_4().child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(label("COPY AND IMPORT"))
                .when_some(self.tools.clipboard.as_ref(), |d, c| d.child(source(c)))
                .child(hint(
                    "Edits are saved to a new world folder. Keep the source worlds closed.",
                ))
                .child(
                    div()
                        .p_3()
                        .rounded_md()
                        .bg(rgb(BASE))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            row()
                                .flex_wrap()
                                .justify_between()
                                .child(label("Offset"))
                                .child(button(cx, "Reset offset", Action::Original, false)),
                        )
                        .child(
                            div()
                                .font_family("Consolas")
                                .text_color(rgb(0xffce77))
                                .child(format!("X {x:+}    Z {z:+}")),
                        )
                        .child(hint(
                            "Drag the gold preview. Use arrow keys to move one chunk at a time.",
                        )),
                )
                .child(setting(
                    cx,
                    "Overwrite",
                    Action::Overwrite,
                    self.tools.overwrite,
                ))
                .when(self.count > 0, |d| {
                    d.child(setting(
                        cx,
                        "Limit to selection",
                        Action::LimitPaste,
                        self.tools.limit,
                    ))
                })
                .child(
                    row()
                        .child(button(cx, "Y −", Action::Vertical(-1), false))
                        .child(
                            div()
                                .flex_1()
                                .text_center()
                                .text_size(px(12.))
                                .child(format!("{:+} {}", self.tools.vertical * 16, tr("blocks"))),
                        )
                        .child(button(cx, "Y +", Action::Vertical(1), false)),
                )
                .child(label("SOURCE SECTIONS"))
                .child(self.entry(cx, Field::Sections))
                .child(hint("Use : for all sections or a range such as -4:3,6."))
                .child(setting(
                    cx,
                    "Update structure links",
                    Action::ImportLinks,
                    self.tools.structure_links,
                ))
                .child(hint(
                    "Also updates links in nearby chunks. Their blocks stay in place.",
                )),
        );
        // Keep consequences and actions in view while scrolling through the settings.
        shell()
            .child(self.scroll_panel(ScrollPanel::Tools, body, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_2()
                    .px_4()
                    .py_3()
                    .bg(rgb(BASE))
                    .border_t_1()
                    .border_color(rgb(EDGE))
                    .child(
                        row()
                            .flex_wrap()
                            .child(label("Chunks to import"))
                            .child(div().flex_1())
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(if ready { ACCENT } else { 0xffce77 }))
                                    .child(count),
                            ),
                    )
                    .when(shifted, |d| {
                        d.child(hint(COMMAND_WARNING).text_color(rgb(0xffce77)))
                    })
                    .child(hint(if self.tools.overwrite {
                        "Existing chunks will be replaced."
                    } else {
                        "Only empty locations will be filled."
                    }))
                    .child(
                        row()
                            .flex_wrap()
                            .child(
                                button(cx, "Save import", Action::Job(Command::Paste), ready)
                                    .opacity(if ready { 1.0 } else { 0.45 }),
                            )
                            .child(button(cx, "Cancel", Action::CancelPaste, false)),
                    ),
            )
    }
}
