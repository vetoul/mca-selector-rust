//! A picker changes only the selected draft row. A source choice never
//! inserts half a rule, and an explicit state or block entity stays intact.
use super::{Draft, Field, InvalidRow, Page, Studio, field_search::Target};
use anyhow::{Context, Result};
use mca_selector::changes::fields::BlockDestination;

impl Draft {
    pub(super) fn editing_field(&self, name: &str) -> bool {
        self.editing_value() && self.rows[self.selected].field.name == name
    }

    pub(super) fn picking_name(&self) -> bool {
        matches!(
            self.page,
            Page::Biomes | Page::Structures { .. } | Page::Source(_) | Page::Destination { .. }
        )
    }

    pub(super) fn search(&self) -> Option<Target> {
        match self.page {
            Page::Fields => Some(Target::Change),
            Page::Biomes => Some(Target::ChangeBiome),
            Page::Structures { .. } => Some(Target::ChangeStructure),
            Page::Source(_) => Some(Target::BlockSource),
            Page::Destination { .. } => Some(Target::BlockDestination),
            _ => None,
        }
    }

    pub(in super::super) fn picked_name(&self, target: Target) -> Option<&str> {
        if self.search() != Some(target) {
            return None;
        }
        match &self.page {
            Page::Biomes => Some(self.value()),
            Page::Structures { append: false } => self.value().rsplit(',').next(),
            Page::Source(name) => *name,
            Page::Destination {
                span: Some(span), ..
            } => self.value().get(span.clone()),
            _ => None,
        }
    }

    pub(in super::super) fn replacement_source(&self) -> Option<&'static str> {
        if let Page::Destination { source, .. } = self.page {
            Some(source)
        } else {
            None
        }
    }
}

impl Studio {
    pub(super) fn pick_field_name(
        &mut self,
        target: Target,
        name: Option<&'static str>,
    ) -> Result<()> {
        let Some(draft) = self.changes.as_mut().filter(|d| d.search() == Some(target)) else {
            return Ok(());
        };
        let Some(name) = name else {
            draft.page = Page::Editor;
            return Ok(());
        };
        let change = match &draft.page {
            Page::Source(_) => {
                let slot = draft.rows[draft.selected]
                    .block_destination(name)
                    .context(InvalidRow(draft.selected))?;
                let span = match slot {
                    BlockDestination::Manual(span) => {
                        // Keep advanced expressions in the text editor.
                        draft.page = Page::Editor;
                        self.edit(Field::ChangeValue);
                        self.highlight_assignment(span);
                        return Ok(());
                    }
                    BlockDestination::New => None,
                    BlockDestination::Simple(span) => Some(span),
                };
                draft.page = Page::Destination { source: name, span };
                return Ok(());
            }
            Page::Destination { source, span: None } => {
                let value = draft.value();
                let separator = if value.trim().is_empty() || value.trim_end().ends_with(',') {
                    ""
                } else {
                    ","
                };
                Some((
                    value.len()..value.len(),
                    format!("{separator}{source}={name}"),
                ))
            }
            Page::Destination {
                span: Some(span), ..
            } => {
                let current = &draft.value()[span.clone()];
                let quote = if current.starts_with('\'') { "'" } else { "" };
                let prefix = if current.trim_matches('\'').starts_with("minecraft:") {
                    "minecraft:"
                } else {
                    ""
                };
                Some((span.clone(), format!("{quote}{prefix}{name}{quote}")))
            }
            Page::Structures { append } => target.replacement(draft.value(), name, *append),
            _ => return Ok(()),
        };
        draft.page = Page::Editor;
        if let Some((range, text)) = change {
            self.insert_choice(Field::ChangeValue, range, &text)?;
        }
        Ok(())
    }
}
