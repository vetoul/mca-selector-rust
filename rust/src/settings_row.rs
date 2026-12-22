//! One full-width control for binary settings in narrow side panels.
use super::*;

/// Persistent on/off choices have a distinct shape from commands. Keep the
/// whole row clickable and let long translations wrap before the indicator.
pub(super) fn setting(
    cx: &mut Context<Studio>,
    name: &'static str,
    action: Action,
    on: bool,
) -> impl IntoElement + use<> {
    let track = div()
        .flex_none()
        .flex()
        .items_center()
        .w(px(30.))
        .h(px(17.))
        .px(px(2.5))
        .rounded_full()
        .bg(rgb(if on { ACCENT } else { 0x596d80 }))
        .when(on, |d| d.justify_end())
        .child(
            div()
                .size(px(12.))
                .rounded_full()
                .bg(rgb(if on { 0x092a24 } else { FG })),
        );
    row()
        .id(name)
        .flex_none()
        .min_h(px(34.))
        .px(px(10.))
        .py(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .bg(rgb(if on { 0x1e3a3d } else { 0x222f3d }))
        .hover(move |s| s.bg(rgb(if on { 0x294a4a } else { 0x304153 })))
        .text_color(rgb(FG))
        .text_size(px(13.))
        .line_height(px(17.))
        .font_weight(FontWeight::MEDIUM)
        .child(div().flex_1().min_w_0().child(tr(name)))
        .child(track)
        .on_click(cx.listener(move |this, _, win, cx| this.act(action, win, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Panel(Entity<Studio>);

    impl Render for Panel {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |s, cx| {
                div()
                    .flex()
                    .flex_col()
                    .w(px(240.))
                    .child(setting(
                        cx,
                        "Overwrite",
                        Action::Overwrite,
                        s.tools.overwrite,
                    ))
                    .child(setting(
                        cx,
                        "Limit to selection",
                        Action::LimitPaste,
                        s.tools.limit,
                    ))
                    .child(setting(
                        cx,
                        "Update structure links",
                        Action::ImportLinks,
                        s.tools.structure_links,
                    ))
            })
        }
    }

    #[gpui::test]
    fn import_switches_accept_label_and_indicator_clicks_without_saving(cx: &mut TestAppContext) {
        let (panel, cx) =
            cx.add_window_view(|window, cx| Panel(cx.new(|cx| Studio::empty(None, window, cx))));
        cx.run_until_parked();
        let studio = panel.read_with(cx, |panel, _| panel.0.clone());
        for (i, y) in [17., 51., 85.].into_iter().enumerate() {
            for (x, on) in [(20., true), (217., false)] {
                cx.simulate_click(point(px(x), px(y)), Default::default());
                studio.read_with(cx, |s, _| {
                    let mut expected = [false; 3];
                    expected[i] = on;
                    assert_eq!(
                        [s.tools.overwrite, s.tools.limit, s.tools.structure_links],
                        expected
                    );
                    assert!(!s.busy && s.writing.is_none());
                });
            }
        }
    }
}
