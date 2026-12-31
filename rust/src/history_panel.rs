//! Recently opened worlds, with independent entries for each dimension.
use super::*;
impl Studio {
    pub(super) fn history_panel(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .w(px(panel_width()))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .p_4()
            .gap_3()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .child(
                row()
                    .child(label("Open recent"))
                    .child(div().flex_1())
                    .when(self.world.is_some(), |d| {
                        d.child(button(cx, "Back", Action::History, false))
                    }),
            )
            .child(
                div()
                    .id("recent-worlds")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(div().flex().flex_col().gap_2().children(
                        self.recent.iter().enumerate().map(|(index, entry)| {
                            let name = entry
                                .path
                                .file_name()
                                .unwrap_or(entry.path.as_os_str())
                                .to_string_lossy()
                                .into_owned();
                            let location = entry.path.to_string_lossy();
                            let location = location
                                .strip_prefix(r"\\?\")
                                .unwrap_or(&location)
                                .to_owned();
                            let current = self.world.as_ref().is_some_and(|w| {
                                w.base == entry.path
                                    && w.stored_dimension() == entry.dimension
                                    && entry.folder.as_ref().is_none_or(|path| path == &w.root)
                                    && crate::input_paths::InputPaths::current(w) == entry.inputs
                            });
                            div()
                                .id(("recent-world", index))
                                .flex()
                                .flex_col()
                                .gap_1()
                                .p_3()
                                .rounded_md()
                                .cursor_pointer()
                                .bg(rgb(if current { 0x1f3c40 } else { 0x222f3d }))
                                .hover(|d| d.bg(rgb(0x324657)))
                                .child(
                                    div()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(rgb(ACCENT))
                                        .child(if entry.dimension == World::TERRAIN_ONLY {
                                            tr("Terrain").to_owned()
                                        } else if entry.inputs.paths().any() {
                                            format!(
                                                "{}  ·  {}",
                                                entry.dimension,
                                                tr("Custom paths")
                                            )
                                        } else {
                                            entry.dimension.clone()
                                        }),
                                )
                                .child(
                                    div()
                                        .truncate()
                                        .text_ellipsis_middle()
                                        .text_size(px(11.))
                                        .text_color(rgb(MUTED))
                                        .child(location),
                                )
                                .on_click(cx.listener(move |this, _, win, cx| {
                                    this.act(Action::OpenRecent(index), win, cx)
                                }))
                        }),
                    )),
            )
            .child(button(cx, "Clear", Action::ClearHistory, false))
    }
}
