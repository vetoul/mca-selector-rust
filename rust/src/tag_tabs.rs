//! Each tab owns its navigation. Only the active tab owns a row cache,
//! bulk selection or editable fields. History stores the position of the
//! edited layer, never another copy of the other tabs or their records.
use super::*;
use std::mem;

#[derive(Default)]
pub(super) struct Position {
    pub path: Vec<String>,
    pub packing: Option<Packing>,
    pub first: usize,
}

#[derive(Default)]
pub(super) struct Tab {
    position: Position,
    row: Option<usize>,
    snbt: bool,
    jump: String,
}

impl Editor {
    fn take_position(&mut self) -> Position {
        Position {
            path: mem::take(&mut self.path),
            packing: self.packing,
            first: self.view.first,
        }
    }

    // Unchanged layers are not affected by restoring a checkpoint.
    // Their row numbers refer to the same ordered set of keys.
    fn leave_for(&mut self, layer: &'static str, input: &mut Inputs) -> Tab {
        let row = if self.selected.is_some() && self.marked.count <= 1 {
            self.doc
                .get(self.layer, &self.path)
                .ok()
                .and_then(|root| self.visible_selection(&root))
        } else {
            None
        };
        let tab = Tab {
            position: self.take_position(),
            row,
            snbt: self.snbt,
            jump: mem::take(&mut input.index),
        };
        self.inactive.insert(self.layer, tab);
        self.layer = layer;
        self.inactive.remove(layer).unwrap_or_default()
    }

    fn show_position(&mut self, position: Position, input: &mut Inputs) {
        self.reset();
        self.snbt = false;
        input.index.clear();
        input.name.clear();
        input.value.clear();
        self.path = position.path;
        let Ok(root) = self.doc.get(self.layer, &self.path) else {
            self.path.clear();
            return;
        };
        if let Some(layout) = position.packing
            && matches!(root.as_ref(), Value::LongArray(_))
        {
            self.packing = Some(layout);
            input.bits = layout.bits().to_string();
        }
        let count = self.count(&root);
        self.view
            .reset(position.first.min(count.saturating_sub(self.view.capacity)));
    }

    pub(super) fn switch_tab(&mut self, layer: &'static str, input: &mut Inputs) -> Result<()> {
        ensure!(
            mca_selector::region::LAYERS.contains(&layer),
            "unknown layer"
        );
        if self.layer == layer {
            self.show_position(Position::default(), input);
            return Ok(());
        }

        let tab = self.leave_for(layer, input);
        self.show_position(tab.position, input);
        input.index = tab.jump;
        if let Some(row) = tab.row {
            // Recreate the fields from staged NBT. Never reinstate a draft
            // from before the user switched tabs or a bulk edit target.
            self.apply(Tool::Row(row), input)?;
            if tab.snbt && self.can_set() && self.marked.count == 0 {
                self.apply(Tool::Snbt(true), input)?;
            }
        }
        Ok(())
    }

    pub(super) fn restore_edit(&mut self, forward: bool, input: &mut Inputs) -> Result<()> {
        let index = self.history.target(forward)?;
        let target = &self.history.entries[index];
        let layer = target.layer;
        let doc = self.doc.checkpoint();
        // Rebuilding a compacted snapshot can fail. Until it succeeds keep
        // both the visible tab and the history cursor exactly where they are.
        self.doc.restore(&target.doc)?;
        let position = if layer == self.layer {
            self.take_position()
        } else {
            self.leave_for(layer, input).position
        };
        let previous = mem::replace(
            &mut self.history.entries[index],
            Snapshot {
                doc,
                layer,
                position,
            },
        );
        self.history.cursor = index + usize::from(forward);
        self.history.revise_and_trim();
        self.show_position(previous.position, input);
        Ok(())
    }
}
