use super::*;
use mca_selector::changes::fields;

pub(super) const COMMAND_WARNING: &str =
    "Moving chunks leaves commands inside command blocks unchanged.";

pub(super) const DISTANT_LINKS: &str = "Include distant links";
pub(super) const LINK_WARNING: &str =
    "Scans the entire dimension. Links far outside the selection may change.";

fn link_hint(scope: LinkScope) -> Div {
    match scope {
        LinkScope::Dimension => hint(LINK_WARNING).text_color(rgb(0xffce77)),
        LinkScope::Nearby => {
            hint("Also updates links in nearby chunks. Their blocks stay in place.")
        }
    }
}

fn hint(text: &'static str) -> Div {
    div()
        .text_size(px(12.))
        .text_color(rgb(MUTED))
        .child(tr(text))
}

// Keep the changing part identical in both places so GPUI can reuse its
// shaped line. The localized label uses the surrounding UI font separately.
pub(super) fn offset_readout((x, z): (i32, i32)) -> Div {
    div()
        .font_family("Consolas")
        .text_size(px(14.))
        .text_color(rgb(0xffce77))
        .child(format!("X {x:+}    Z {z:+}"))
}

/// The two destination counts come from the same completed placement. In
/// particular, never show an old conflict count while dragging a large paste.
fn placement_rows(
    preview: Option<&anyhow::Result<mca_selector::relocate::ImportCounts>>,
    overwrite: bool,
) -> [(&'static str, String, u32); 3] {
    let occupied = if overwrite {
        "To overwrite"
    } else {
        "Skipped (occupied)"
    };
    match preview {
        Some(Ok(counts)) => {
            let total = counts.affected(overwrite);
            [
                (
                    "Chunks to import",
                    formatted(total),
                    if total == 0 { 0xffce77 } else { ACCENT },
                ),
                ("Empty locations", formatted(counts.empty), MUTED),
                (
                    occupied,
                    formatted(counts.occupied),
                    if overwrite && counts.occupied > 0 {
                        0xffce77
                    } else {
                        MUTED
                    },
                ),
            ]
        }
        other => {
            let (status, blank) = if other.is_none() {
                ("…", "…")
            } else {
                (tr("Outside world limits"), "—")
            };
            [
                ("Chunks to import", status.into(), 0xffce77),
                ("Empty locations", blank.into(), MUTED),
                (occupied, blank.into(), MUTED),
            ]
        }
    }
}

fn placement_row((name, value, color): (&'static str, String, u32)) -> Div {
    row()
        .flex_wrap()
        .justify_between()
        .child(label(name))
        .child(
            div()
                .flex_none()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(color))
                .child(value),
        )
}

fn source(clip: &jobs::Clipboard) -> Div {
    let name = clip
        .source_base()
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let unit = ui_numbers::chunk_unit(clip.count);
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
    fn change_command(&self, cx: &mut Context<Self>, script: bool) -> Div {
        let group = || div().flex().flex_col().gap(px(9.));
        let heading = group().child(label("CHANGE CHUNK DATA"));
        let (heading, actions) = if script {
            (
                heading.child(hint("Script").text_color(rgb(ACCENT))),
                script_files::newline_hint(),
            )
        } else {
            let actions = group()
                .when(fields::blend_notice(&self.tools.fields), |d| {
                    d.child(hint(fields::BLEND_NOTICE).text_color(rgb(0xf4c766)))
                })
                .child(button(
                    cx,
                    "Edit fields",
                    Action::Fields(field_editor::Edit::Open),
                    false,
                ));
            (
                heading.child(hint("Enter field=value pairs, separated by commas.")),
                actions,
            )
        };
        self.reveal_input(
            group()
                .child(heading)
                .child(self.entry(cx, Field::Changes))
                .child(actions),
            Field::Changes,
            self.panel_scroll(ScrollPanel::Tools),
        )
    }

    pub(super) fn tool_panel(&self, cx: &mut Context<Self>) -> Div {
        if let Some(offset) = self.tools.offset {
            return self.placement_panel(offset, cx);
        }
        let route = Command::Swap.move_route(self.world.as_deref(), &self.selected);
        let script = self.editing_script(Field::Changes).is_some();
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
                .child(self.change_command(cx, script))
                .child(self.script_controls(cx, ScriptTarget::Change))
                .when(!script, |d| {
                    d.child(setting(
                        cx,
                        "Create missing fields",
                        Action::Force,
                        self.tools.force,
                    ))
                })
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
                .when_some(route.as_ref(), |d, path| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(0xffce77))
                            .child(path.clone()),
                    )
                })
                .child(button(
                    cx,
                    if route.is_some() {
                        "Move chunk"
                    } else {
                        "Swap two selected chunks"
                    },
                    Action::Job(Command::Swap),
                    false,
                ))
                .child(divider())
                .child(setting(
                    cx,
                    DISTANT_LINKS,
                    Action::DistantCopyLinks,
                    self.tools.copy_links == LinkScope::Dimension,
                ))
                .child(link_hint(self.tools.copy_links))
                .child(button(
                    cx,
                    if route.is_some() {
                        "Move with structure links"
                    } else {
                        "Swap with structure links"
                    },
                    Action::Job(Command::SwapLinked),
                    false,
                ))
                .child(button(
                    cx,
                    "Remove chunks and links",
                    Action::Job(Command::DeleteLinked),
                    false,
                ))
                .when(self.tools.copy_links == LinkScope::Nearby, |d| {
                    d.child(hint(
                        "Saves a copy without selected chunks or nearby structure links to them.",
                    ))
                })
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
        let rows = placement_rows(self.placement_counts(), self.tools.overwrite);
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
                                .child(button(cx, "Edit offset", Action::EditOffset, false))
                                .child(button(cx, "Reset offset", Action::Original, false)),
                        )
                        .child(offset_readout((x, z)))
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
                .child(setting(
                    cx,
                    "Limit to selection",
                    Action::LimitPaste,
                    self.tools.limit,
                ))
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
                    self.tools.structure_links.is_some(),
                ))
                .when_some(self.tools.structure_links, |d, scope| {
                    d.child(setting(
                        cx,
                        DISTANT_LINKS,
                        Action::DistantImportLinks,
                        scope == LinkScope::Dimension,
                    ))
                    .child(link_hint(scope))
                }),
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
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(rows.into_iter().map(placement_row)),
                    )
                    .when(shifted, |d| {
                        d.child(hint(COMMAND_WARNING).text_color(rgb(0xffce77)))
                    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use mca_selector::relocate::ImportCounts;

    #[test]
    fn placement_shows_only_current_destinations_and_warns_for_actual_overwrites() {
        for (empty, occupied) in [(0, 0), (12, 0), (0, 7), (12, 7), (4_194_304, 13_800)] {
            let result = Ok(ImportCounts { empty, occupied });
            for overwrite in [false, true] {
                let [total, free, existing] = placement_rows(Some(&result), overwrite);
                assert_eq!(
                    total.1,
                    formatted(if overwrite { empty + occupied } else { empty })
                );
                assert_eq!(free.1, formatted(empty));
                assert_eq!(
                    existing.0,
                    if overwrite {
                        "To overwrite"
                    } else {
                        "Skipped (occupied)"
                    }
                );
                assert_eq!(existing.1, formatted(occupied));
                assert_eq!(existing.2 == 0xffce77, overwrite && occupied != 0);
            }
        }

        let pending = placement_rows(None, true);
        assert!(pending.iter().all(|row| row.1 == "…"));
        let outside = placement_rows(Some(&Err(anyhow::anyhow!("overflow"))), false);
        assert_eq!(outside[0].1, tr("Outside world limits"));
        assert!(outside[1..].iter().all(|row| row.1 == "—"));
    }
}
