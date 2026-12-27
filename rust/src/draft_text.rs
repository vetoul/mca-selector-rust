//! A draft text edit only replaces the corresponding visual rows. Keep it
//! separate from the main inputs whose Enter actions can start a job.
use super::*;
use field_editor::Edit as Change;
use rule_builder::Edit as Rule;

#[derive(Clone, Copy)]
pub(super) enum DraftText {
    Query,
    Fields,
}

impl DraftText {
    fn title(self) -> &'static str {
        match self {
            Self::Query => "Edit query",
            Self::Fields => "Edit command",
        }
    }

    pub(super) fn link(
        self,
        preview: Option<SharedString>,
        cx: &mut Context<Studio>,
    ) -> impl IntoElement + use<> {
        let (id, shortcut, edit) = match self {
            Self::Query => ("edit-rule-query", "Ctrl+F", Action::Rules(Rule::Query)),
            Self::Fields => (
                "edit-field-command",
                "Ctrl+N",
                Action::Fields(Change::Command),
            ),
        };
        let caption = div().flex_1().min_w_0().truncate();
        let title = tr(self.title());
        row()
            .id(id)
            .aria_label(title)
            .h(px(28.))
            .flex_none()
            .px_2()
            .rounded_md()
            .bg(rgb(BASE))
            .hover(|s| s.bg(rgb(0x324657)))
            .cursor_pointer()
            .text_size(px(12.))
            .child(
                div()
                    .text_color(rgb(ACCENT))
                    .font_family("Consolas")
                    .child("</>"),
            )
            .child(match preview {
                Some(source) => caption.font_family("Consolas").child(source),
                None => caption.child(title),
            })
            .child(div().flex_none().text_color(rgb(MUTED)).child(shortcut))
            .on_click(cx.listener(move |s, _, win, cx| s.act(edit, win, cx)))
    }

    pub(super) fn panel(
        self,
        studio: &Studio,
        cx: &mut Context<Studio>,
        #[cfg(test)] bounds: Rc<Cell<[Bounds<Pixels>; 2]>>,
    ) -> Div {
        let (heading, field, apply, cancel, update) = match self {
            Self::Query => (
                "CHUNK FILTER",
                Field::RuleQuery,
                "Update rules",
                Action::Rules(Rule::Back),
                Action::Rules(Rule::Update),
            ),
            Self::Fields => (
                "CHANGE CHUNK DATA",
                Field::DraftCommand,
                "Update fields",
                Action::Fields(Change::Back),
                Action::Fields(Change::Update),
            ),
        };
        let actions = row()
            .flex_wrap()
            .child(button(cx, "Cancel", cancel, false))
            .child(button(cx, apply, update, true));
        #[cfg(test)]
        let actions = actions.on_children_prepainted(move |items, _, _| {
            if let &[cancel, update] = items.as_slice() {
                bounds.set([cancel, update]);
            }
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(label(heading))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr(self.title())),
            )
            .child(studio.entry(cx, field))
            .child(actions)
            .child(
                div()
                    .mt_1()
                    .text_color(rgb(MUTED))
                    .text_size(px(12.))
                    .child(format!("Enter   ·   {}", tr(apply)))
                    .child(
                        div()
                            .mt_1()
                            .child(format!("Shift+Enter   ·   {}", tr("New line"))),
                    ),
            )
    }
}

#[cfg(all(test, windows))]
pub(super) fn click_button(
    buttons: Rc<Cell<[Bounds<Pixels>; 2]>>,
    button: usize,
    win: &mut Window,
    cx: &mut App,
) -> anyhow::Result<()> {
    win.draw(cx).clear(cx);
    let bounds = buttons.get()[button];
    anyhow::ensure!(
        bounds.size.width >= px(32.)
            && bounds.size.height >= px(26.)
            && bounds.left() >= px(0.)
            && bounds.right() <= px(panel_width())
            && bounds.top() >= px(0.)
            && bounds.bottom() <= win.viewport_size().height,
        "{bounds:?}"
    );
    let position = bounds.center();
    win.dispatch_event(
        MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        }
        .to_platform_input(),
        cx,
    );
    win.dispatch_event(
        MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers: Default::default(),
            click_count: 1,
        }
        .to_platform_input(),
        cx,
    );
    win.draw(cx).clear(cx);
    Ok(())
}
