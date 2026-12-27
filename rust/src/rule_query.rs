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
        let preview = (!typing).then(|| {
            self.revision
                .preview
                .get_or_init(|| self.root.preview(128).into())
                .clone()
        });
        DraftText::Query.link(preview, cx)
    }

    pub(super) fn query_editor(&self, studio: &Studio, cx: &mut Context<Studio>) -> Div {
        DraftText::Query.panel(
            studio,
            cx,
            #[cfg(test)]
            self.query_buttons.clone(),
        )
    }
}
