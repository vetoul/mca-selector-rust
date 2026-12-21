//! Shared stage names and literal controls for filters and field changes.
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

#[derive(Clone, Copy)]
pub(super) enum Choice {
    Exact,
    Namespace,
    Stage(usize),
}

impl Choice {
    pub(super) fn apply(self, current: &str) -> Result<String> {
        let current = current.trim();
        let exact = exact_name(current);
        Ok(match self {
            Self::Exact => {
                ensure!(can_toggle(current), "Choose a single status");
                match exact {
                    Some(name) => name.to_owned(),
                    None => format!("'{current}'"),
                }
            }
            Self::Namespace => {
                let name = exact.context("Choose an exact name")?;
                ensure!(can_toggle(current), "Choose a single status");
                if let Some(short) = name.strip_prefix("minecraft:") {
                    format!("'{short}'")
                } else {
                    ensure!(!name.contains(':'), "Custom namespace");
                    format!("'minecraft:{name}'")
                }
            }
            Self::Stage(index) => {
                let stage = STATUS_NAMES.get(index).context("Unknown status")?;
                let name = if exact.unwrap_or(current).starts_with("minecraft:") {
                    format!("minecraft:{stage}")
                } else {
                    (*stage).to_owned()
                };
                if exact.is_some() {
                    format!("'{name}'")
                } else {
                    name
                }
            }
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum Target {
    Filter,
    Change,
}

impl Target {
    fn action(self, choice: Choice) -> Action {
        match self {
            Self::Filter => Action::Rules(rule_builder::Edit::Status(choice)),
            Self::Change => Action::Fields(field_editor::Edit::Status(choice)),
        }
    }

    pub(super) fn controls(self, value: &str, cx: &mut Context<Studio>) -> Div {
        let value = value.trim();
        row()
            .gap_1()
            .flex_wrap()
            .when(can_toggle(value), |d| {
                d.child(button(
                    cx,
                    "Exact name",
                    self.action(Choice::Exact),
                    exact_name(value).is_some(),
                ))
            })
            .when_some(
                exact_name(value).filter(|s| {
                    can_toggle(value) && (!s.contains(':') || s.starts_with("minecraft:"))
                }),
                |d, name| {
                    d.child(button(
                        cx,
                        "minecraft:",
                        self.action(Choice::Namespace),
                        name.starts_with("minecraft:"),
                    ))
                },
            )
    }

    pub(super) fn stages(self, value: &str, cx: &mut Context<Studio>) -> Div {
        let back = match self {
            Self::Filter => Action::Rules(rule_builder::Edit::Back),
            Self::Change => Action::Fields(field_editor::Edit::Back),
        };
        let current = value.trim();
        let name = exact_name(current).unwrap_or(current);
        let active = name.strip_prefix("minecraft:").unwrap_or(name);
        let mut list = div().flex().flex_col().gap_1().child(
            row()
                .mb_1()
                .child(label("Choose status"))
                .child(div().flex_1())
                .child(button(cx, "Back", back, false)),
        );
        for (pair, stages) in STATUS_NAMES.chunks(2).enumerate() {
            let mut line = row().gap_1();
            for (col, &stage) in stages.iter().enumerate() {
                let index = pair * 2 + col;
                let selected = stage == active;
                line = line.child(
                    div()
                        .id(("generation-status", index))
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
                            studio.act(self.action(Choice::Stage(index)), window, cx)
                        })),
                );
            }
            list = list.child(line);
        }
        list
    }
}
