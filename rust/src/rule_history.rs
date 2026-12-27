//! Session-local history. Retain only the subtree replaced by an edit.
//! Moves and parsed queries transfer the old root without cloning it.
use super::*;
use std::collections::VecDeque;

struct Hint(&'static str, &'static str);

impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        row()
            .bg(rgb(BASE))
            .border_1()
            .border_color(rgb(EDGE))
            .rounded_md()
            .px_2()
            .py_1()
            .text_size(px(12.))
            .text_color(rgb(FG))
            .child(tr(self.0))
            .child(div().text_color(rgb(MUTED)).child(self.1))
    }
}

impl Builder {
    pub(super) fn history_buttons(&self, cx: &mut Context<Studio>) -> Div {
        let icon = |edit, glyph: &'static str, name: &'static str, key: &'static str| {
            let enabled = self.available(matches!(edit, Edit::Redo));
            div()
                .id(name)
                .aria_label(tr(name))
                .size(px(26.))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .rounded_md()
                .text_size(px(18.))
                .text_color(rgb(if enabled { FG } else { 0x657788 }))
                .tooltip(move |_, cx| cx.new(|_| Hint(name, key)).into())
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|style| style.bg(rgb(0x324657)))
                        .on_click(
                            cx.listener(move |s, _, win, cx| s.act(Action::Rules(edit), win, cx)),
                        )
                })
                .child(glyph)
        };
        let buttons = row()
            .gap_0()
            .flex_none()
            .child(icon(Edit::Undo, "↶", "Undo", "Ctrl+Z"))
            .child(icon(Edit::Redo, "↷", "Redo", "Ctrl+Y"));
        #[cfg(test)]
        let buttons = {
            let bounds = self.history.buttons.clone();
            buttons.on_children_prepainted(move |items, _, _| {
                if let &[undo, redo] = items.as_slice() {
                    bounds.set([undo, redo]);
                }
            })
        };
        buttons
    }
}

const MAX_EDITS: usize = 64;
const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Default)]
pub(super) struct History {
    steps: VecDeque<Step>,
    cursor: usize,
    bytes: usize,
    typing: Option<Step>,
    #[cfg(test)]
    pub(super) buttons: Rc<std::cell::Cell<[Bounds<Pixels>; 2]>>,
}

pub(super) struct Step {
    // Both trees have the same prefix up to the replaced subtree.
    depth: usize,
    before: Vec<Branch>,
    after: Vec<Branch>,
    other: Rule,
    cost: usize,
}

fn heap(rule: &Rule) -> usize {
    let boxed = |child: &Rule| size_of::<Rule>() + heap(child);
    match rule {
        Rule::And(a, b) | Rule::Or(a, b) => boxed(a) + boxed(b),
        Rule::Not(a) => boxed(a),
        Rule::Check(.., value) => value.capacity(),
    }
}

impl Step {
    fn changed(&self, draft: &Builder) -> bool {
        draft.node(&self.before[..self.depth]) != &self.other
    }
}

impl History {
    fn push(&mut self, step: Step) {
        while self.steps.len() > self.cursor {
            self.bytes -= self.steps.pop_back().unwrap().cost;
        }
        self.bytes += step.cost;
        self.steps.push_back(step);
        while self.steps.len() > MAX_EDITS || self.bytes > MAX_BYTES {
            self.bytes -= self.steps.pop_front().unwrap().cost;
        }
        self.cursor = self.steps.len();
    }

    fn take(&mut self, redo: bool) -> Option<&mut Step> {
        if redo {
            let step = self.steps.get_mut(self.cursor)?;
            self.cursor += 1;
            Some(step)
        } else {
            self.cursor = self.cursor.checked_sub(1)?;
            self.steps.get_mut(self.cursor)
        }
    }
}

impl Builder {
    fn snapshot(&self, depth: usize) -> Step {
        Step {
            depth,
            before: self.path.clone(),
            after: Vec::new(),
            other: self.node(&self.path[..depth]).clone(),
            cost: 0,
        }
    }

    pub(super) fn before_edit(&self, command: Edit) -> Option<Step> {
        let depth = match command {
            Edit::Field(_) | Edit::Switch | Edit::Negate | Edit::Compare(_) => self.path.len(),
            Edit::Remove => self.path.len().checked_sub(1)?,
            _ => return None,
        };
        Some(self.snapshot(depth))
    }

    pub(super) fn replace_tree(&mut self, root: Rule, path: Vec<Branch>) {
        let other = std::mem::replace(&mut self.root, root);
        let before = std::mem::replace(&mut self.path, path);
        self.remember(Step {
            depth: 0,
            before,
            after: Vec::new(),
            other,
            cost: 0,
        });
    }

    pub(super) fn remember(&mut self, mut step: Step) {
        if !step.changed(self) {
            return;
        }
        step.after = self.path.clone();
        let current = self.node(&step.before[..step.depth]);
        // Reserve the larger side so undo and redo never need to evict one another.
        step.cost = size_of::<Step>()
            + step.before.capacity()
            + step.after.capacity()
            + heap(&step.other).max(heap(current));
        self.history.push(step);
    }

    pub(super) fn begin_value(&mut self) {
        if self.history.typing.is_none() {
            self.history.typing = Some(self.snapshot(self.path.len()));
        }
    }

    pub(in super::super) fn finish_value(&mut self) {
        if let Some(step) = self.history.typing.take() {
            self.remember(step);
        }
    }

    pub(super) fn available(&self, redo: bool) -> bool {
        let pending = self
            .history
            .typing
            .as_ref()
            .is_some_and(|s| s.changed(self));
        if redo {
            !pending && self.history.cursor < self.history.steps.len()
        } else {
            pending || self.history.cursor > 0
        }
    }

    pub(super) fn restore(&mut self, redo: bool) {
        if let Some(step) = self.history.take(redo) {
            let target = at_mut(&mut self.root, &step.before[..step.depth]);
            std::mem::swap(target, &mut step.other);
            self.path
                .clone_from(if redo { &step.after } else { &step.before });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    fn field(id: &str) -> Edit {
        Edit::Field(FIELDS.iter().position(|field| field.name == id).unwrap())
    }

    #[test]
    fn nested_history_round_trips_even_after_selecting_a_different_row() -> Result<()> {
        let mut b = Builder::open("xPos = 1 AND (Status = full OR zPos = 5)")?;
        let mut checkpoints = Vec::new();
        for (row, commands) in [
            (3, vec![Edit::Status(Choice::Exact)]),
            (2, vec![Edit::Switch]),
            (4, vec![Edit::Compare(Op::Ne)]),
            (4, vec![Edit::Negate]),
            (2, vec![Edit::Pick(Pick::And), field("Entities")]),
            (1, vec![Edit::Pick(Pick::Replace), field("Selection")]),
            (2, vec![Edit::Remove]),
            (0, vec![Edit::Pick(Pick::Or), field("PlayerLocation")]),
        ] {
            b.edit(Edit::Select(row))?;
            let before = (b.root.clone(), b.path.clone());
            for edit in commands {
                b.edit(edit)?;
            }
            assert_ne!(b.root, before.0);
            checkpoints.push((before, (b.root.clone(), b.path.clone())));
        }
        assert_eq!(b.history.steps.len(), checkpoints.len());
        for (before, _) in checkpoints.iter().rev() {
            b.edit(Edit::Select(0))?;
            b.edit(Edit::Undo)?;
            assert_eq!(b.root, before.0);
            assert!(b.path == before.1);
        }
        assert!(!b.available(false));
        for (_, after) in &checkpoints {
            b.edit(Edit::Select(0))?;
            b.edit(Edit::Redo)?;
            assert_eq!(b.root, after.0);
            assert!(b.path == after.1);
        }
        assert!(!b.available(true));
        Ok(())
    }

    #[test]
    fn failed_edits_and_identical_values_keep_redo() -> Result<()> {
        let mut b = Builder::open("xPos = 5")?;
        b.edit(Edit::Compare(Op::Lt))?;
        b.edit(Edit::Undo)?;
        *b.value_mut() = "5".into();
        b.edit(Edit::Compare(Op::Eq))?;
        assert!(b.edit(Edit::Compare(Op::All)).is_err());
        b.edit(Edit::Pick(Pick::Replace))?;
        assert!(b.edit(Edit::Field(usize::MAX)).is_err());
        b.edit(Edit::Back)?;
        assert!(b.available(true) && !b.available(false));
        b.edit(Edit::Redo)?;
        assert_eq!(b.root.source()?, "xPos < 5");
        Ok(())
    }

    #[test]
    fn changing_a_leaf_retains_no_siblings_and_obeys_both_limits() -> Result<()> {
        let large = "a".repeat(64000);
        let mut b = Builder::open(&format!(r#"Selection = "{large}" AND xPos = 0"#))?;
        b.edit(Edit::Select(2))?;
        for n in 1..=100 {
            *b.value_mut() = n.to_string();
            b.finish_value();
        }
        assert_eq!(b.history.steps.len(), MAX_EDITS);
        assert!(b.history.bytes < large.len());
        for _ in 0..MAX_EDITS {
            b.edit(Edit::Undo)?;
        }
        assert_eq!(b.value(), "36");
        assert!(!b.available(false));
        b.edit(Edit::Select(1))?;
        for n in 1..=64 {
            *b.value_mut() = format!("{n}{large}");
            b.finish_value();
            assert!(b.history.bytes <= MAX_BYTES);
        }
        let kept = b.history.steps.len();
        assert!(kept > 0 && kept < MAX_EDITS);
        for _ in 0..kept {
            b.edit(Edit::Undo)?;
        }
        assert_eq!(*b.value(), format!("{}{large}", 64 - kept));
        assert!(!b.available(false));
        for _ in 0..kept {
            b.edit(Edit::Redo)?;
        }
        assert_eq!(*b.value(), format!("64{large}"));
        Ok(())
    }
}
