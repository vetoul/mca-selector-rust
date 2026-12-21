//! Status equality accepts a Minecraft alias or a literal stored name.
use super::*;
use anyhow::{Context as _, Result, ensure};
use mca_selector::query::syntax::STATUS_NAMES;

fn exact_name(value: &str) -> Option<&str> {
    value.strip_prefix('\'')?.strip_suffix('\'')
}

fn can_toggle(value: &str) -> bool {
    let name = exact_name(value).unwrap_or(value);
    !name.is_empty() && !name.contains([',', '\''])
}

impl Builder {
    pub(super) fn status_value(&self) -> Option<&str> {
        match self.node(&self.path) {
            Rule::Check(field, Op::Eq | Op::Ne, value) if field.name == "Status" => {
                Some(value.trim())
            }
            _ => None,
        }
    }

    pub(super) fn toggle_exact(&mut self) -> Result<()> {
        let value = self.status_value().context("Choose a status comparison")?;
        ensure!(can_toggle(value), "Choose a single status");
        *self.value_mut() = match exact_name(value) {
            Some(name) => name.to_owned(),
            None => format!("'{value}'"),
        };
        Ok(())
    }

    pub(super) fn toggle_namespace(&mut self) -> Result<()> {
        let value = self.status_value().context("Choose a status comparison")?;
        let name = exact_name(value).context("Choose an exact name")?;
        ensure!(can_toggle(value), "Choose a single status");
        let next = if let Some(short) = name.strip_prefix("minecraft:") {
            format!("'{short}'")
        } else {
            ensure!(!name.contains(':'), "Custom namespace");
            format!("'minecraft:{name}'")
        };
        *self.value_mut() = next;
        Ok(())
    }

    pub(super) fn select_stage(&mut self, index: usize) -> Result<()> {
        ensure!(self.picker == Some(Pick::Stage), "Choose status");
        let stage = STATUS_NAMES.get(index).context("Unknown status")?;
        let current = self.status_value().context("Choose a status comparison")?;
        let exact = exact_name(current);
        let name = if exact.unwrap_or(current).starts_with("minecraft:") {
            format!("minecraft:{stage}")
        } else {
            (*stage).to_owned()
        };
        *self.value_mut() = if exact.is_some() {
            format!("'{name}'")
        } else {
            name
        };
        self.picker = None;
        Ok(())
    }

    pub(super) fn status_controls(&self, value: &str, cx: &mut Context<Studio>) -> Div {
        row()
            .gap_1()
            .flex_wrap()
            .when(can_toggle(value), |d| {
                d.child(command(
                    cx,
                    "Exact name",
                    Edit::ExactStatus,
                    exact_name(value).is_some(),
                ))
            })
            .when_some(
                exact_name(value).filter(|s| {
                    can_toggle(value) && (!s.contains(':') || s.starts_with("minecraft:"))
                }),
                |d, name| {
                    d.child(command(
                        cx,
                        "minecraft:",
                        Edit::StatusNamespace,
                        name.starts_with("minecraft:"),
                    ))
                },
            )
    }

    pub(super) fn stages(&self, cx: &mut Context<Studio>) -> Div {
        let current = self.status_value().unwrap_or_default();
        let name = exact_name(current).unwrap_or(current);
        let active = name.strip_prefix("minecraft:").unwrap_or(name);
        let mut list = div().flex().flex_col().gap_1().child(
            row()
                .mb_1()
                .child(label("Choose status"))
                .child(div().flex_1())
                .child(command(cx, "Back", Edit::Back, false)),
        );
        for (pair, stages) in STATUS_NAMES.chunks(2).enumerate() {
            let mut line = row().gap_1();
            for (col, &stage) in stages.iter().enumerate() {
                let index = pair * 2 + col;
                let selected = stage == active;
                line = line.child(
                    div()
                        .id(("filter-status", index))
                        .flex_1()
                        .min_w_0()
                        .text_center()
                        .py_2()
                        .rounded_md()
                        .text_size(px(12.))
                        .truncate()
                        .cursor_pointer()
                        .bg(rgb(if selected { 0x1e4648 } else { 0x273443 }))
                        .text_color(rgb(if selected { ACCENT } else { FG }))
                        .hover(|d| d.bg(rgb(0x35475b)))
                        .child(stage)
                        .on_click(cx.listener(move |studio, _, window, cx| {
                            studio.act(Action::Rules(Edit::Stage(index)), window, cx)
                        })),
                );
            }
            list = list.child(line);
        }
        list
    }
}
