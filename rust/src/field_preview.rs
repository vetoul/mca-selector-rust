//! Keep at most one read in flight. A selection change or reload can make a
//! reply stale, so check both input identities before displaying or using it.
use super::*;
use mca_selector::changes::fields::Current;
use std::sync::Weak;

struct Request {
    world: Weak<World>,
    scope: Weak<Selection>,
    result: Option<anyhow::Result<Current>>,
}

impl Request {
    fn matches(&self, world: &Arc<World>, selection: &Arc<Selection>) -> bool {
        self.world.as_ptr() == Arc::as_ptr(world) && self.scope.as_ptr() == Arc::as_ptr(selection)
    }
}

#[derive(Default)]
pub(super) struct Preview(Option<Request>);

impl Preview {
    pub(super) fn complete(&mut self, result: anyhow::Result<Current>) {
        if let Some(req) = &mut self.0 {
            req.result = Some(result);
        }
    }

    fn current(
        &self,
        world: &Arc<World>,
        selection: &Arc<Selection>,
    ) -> Option<&anyhow::Result<Current>> {
        let req = self
            .0
            .as_ref()
            .filter(|req| req.matches(world, selection))?;
        req.result.as_ref()
    }
}

impl Studio {
    pub(super) fn load_field_preview(&mut self) {
        if self.count != 1
            || !self.tools_open
            || self.tools.offset.is_some()
            || !self.changes.as_ref().is_some_and(|d| d.editing_value())
        {
            return;
        }
        let Some(world) = &self.world else { return };
        if self
            .field_preview
            .0
            .as_ref()
            .is_some_and(|req| req.result.is_none() || req.matches(world, &self.selected))
        {
            return;
        }
        self.field_preview.0 = Some(Request {
            world: Arc::downgrade(world),
            scope: Arc::downgrade(&self.selected),
            result: None,
        });
        let (world, selection, tx) = (world.clone(), self.selected.clone(), self.tx.clone());
        rayon::spawn(move || {
            let _ = tx.try_send(Message::Fields(Current::read(&world, &selection)));
        });
    }

    fn snapshot(&self) -> Option<&anyhow::Result<Current>> {
        if self.count != 1 {
            return None;
        }
        self.field_preview
            .current(self.world.as_ref()?, &self.selected)
    }

    pub(super) fn current_value(&self, name: &str) -> Option<&str> {
        self.snapshot()?.as_ref().ok()?.value(name)
    }

    pub(super) fn stored_value(&self, name: &str, cx: &mut Context<Self>) -> Div {
        let (text, can_use) = match self.snapshot() {
            None => ("…".to_owned(), false),
            Some(Err(_)) => (tr("Unavailable").to_string(), false),
            Some(Ok(data)) => {
                let value = data.value(name);
                (
                    format!(
                        "{}, {}   ·   {}",
                        data.chunk.0,
                        data.chunk.1,
                        value.unwrap_or_else(|| tr("Missing"))
                    ),
                    value.is_some(),
                )
            }
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(BASE))
            .child(
                row()
                    .child(label("Current value"))
                    .child(div().flex_1())
                    .flex_wrap()
                    .when(can_use, |d| {
                        d.child(button(
                            cx,
                            "Use current",
                            Action::Fields(field_editor::Edit::UseCurrent),
                            false,
                        ))
                    }),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(ACCENT))
                    .truncate()
                    .child(text),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_values_only_belong_to_the_originating_world_and_selection() -> anyhow::Result<()> {
        let tmp = tempfile::tempdir()?;
        let path = tmp.path().join("sample");
        mca_selector::fixture::generate(&path, 1, false)?;
        let w = Arc::new(World::open(&path)?);
        let mut single = Selection::default();
        single.set(3, 7, true);
        let selected = Arc::new(single.clone());
        let mut preview = Preview(Some(Request {
            world: Arc::downgrade(&w),
            scope: Arc::downgrade(&selected),
            result: None,
        }));
        assert!(preview.current(&w, &selected).is_none());
        let data = Current::read(&w, &selected)?;
        preview.complete(Ok(data));
        assert_eq!(
            preview
                .current(&w, &selected)
                .unwrap()
                .as_ref()
                .unwrap()
                .chunk,
            (3, 7)
        );
        assert!(preview.current(&w, &Arc::new(single)).is_none());
        let reloaded = Arc::new(World::open(&path)?);
        assert!(preview.current(&reloaded, &selected).is_none());
        Ok(())
    }
}
