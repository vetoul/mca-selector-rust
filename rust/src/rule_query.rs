//! The draft query uses the native text editor. Only accepting its syntax
//! replaces the visual tree, and neither view executes a filter.
use super::*;

#[cfg(test)]
#[path = "rule_query_tests.rs"]
mod tests;

impl Builder {
    pub(super) fn begin_query(&mut self) -> anyhow::Result<()> {
        let source = self.root.editor_source()?;
        self.finish_value();
        self.picker = None;
        self.pending_path = None;
        self.revision = Rc::default();
        self.query = Some(source);
        Ok(())
    }

    pub(super) fn finish_query(&mut self, accept: bool) -> anyhow::Result<()> {
        if accept && let Some(source) = &self.query {
            let next = Rule::parse(source)?;
            if next != self.root {
                // Make sure Use filter will preserve grouping and quoted values.
                next.source()?;
                self.replace_tree(next, Vec::new());
                self.revision = Rc::default();
            }
        }
        self.query = None;
        self.reveal_active();
        Ok(())
    }

    pub(super) fn query_preview(
        &self,
        typing: bool,
        cx: &mut Context<Studio>,
    ) -> impl IntoElement + use<> {
        // A stable shortcut avoids laying out a third copy of every keystroke.
        let caption = div().flex_1().min_w_0().truncate();
        let caption = if typing {
            caption.child(tr("Edit query"))
        } else {
            let preview = self
                .revision
                .preview
                .get_or_init(|| self.root.preview(128).into());
            caption.font_family("Consolas").child(preview.clone())
        };
        row()
            .id("edit-rule-query")
            .aria_label(tr("Edit query"))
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
            .child(caption)
            .child(div().flex_none().text_color(rgb(MUTED)).child("Ctrl+F"))
            .on_click(cx.listener(|s, _, win, cx| s.act(Action::Rules(Edit::Query), win, cx)))
    }

    pub(super) fn query_editor(&self, studio: &Studio, cx: &mut Context<Studio>) -> Div {
        let actions = row()
            .flex_wrap()
            .child(command(cx, "Cancel", Edit::Back, false))
            .child(command(cx, "Update rules", Edit::Update, true));
        #[cfg(test)]
        let actions = {
            let bounds = self.query_buttons.clone();
            actions.on_children_prepainted(move |items, _, _| {
                if let &[cancel, update] = items.as_slice() {
                    bounds.set([cancel, update]);
                }
            })
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(label("CHUNK FILTER"))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Edit query")),
            )
            .child(studio.entry(cx, Field::RuleQuery))
            .child(actions)
            .child(
                div()
                    .mt_1()
                    .text_color(rgb(MUTED))
                    .text_size(px(12.))
                    .child(format!("Enter   ·   {}", tr("Update rules")))
                    .child(
                        div()
                            .mt_1()
                            .child(format!("Shift+Enter   ·   {}", tr("New line"))),
                    ),
            )
    }
}
