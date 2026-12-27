//! Staged field edits. Nothing here writes world data or creates output paths.
use super::*;
use anyhow::ensure;
use mca_selector::changes::fields::{
    BLEND_NOTICE, CODECS, Current, DuplicateField, FIELDS, Input, InvalidAssignment, InvalidRow,
    Row,
};
use status_picker::{Choice, Target};

const PAGE: usize = 5;

#[derive(Clone, Copy)]
pub(super) enum Edit {
    Open,
    Cancel,
    Choose,
    ChooseStatus,
    Status(Choice),
    Back,
    Add(usize),
    Select(usize),
    Remove,
    Value(&'static str),
    UseCurrent,
    Use,
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Fields,
    Editor,
    Stages,
}

pub(super) struct Draft {
    rows: Vec<Row>,
    selected: usize,
    page: Page,
    pub(super) scroll: ScrollHandle,
}

impl Draft {
    fn open(text: &str) -> anyhow::Result<Self> {
        let rows = Row::parse(text)?;
        Ok(Self {
            page: if rows.is_empty() {
                Page::Fields
            } else {
                Page::Editor
            },
            rows,
            selected: 0,
            scroll: ScrollHandle::default(),
        })
    }

    pub(super) fn editing_value(&self) -> bool {
        self.page == Page::Editor && !self.rows.is_empty()
    }

    pub(super) fn value(&self) -> &String {
        &self.rows[self.selected].value
    }

    pub(super) fn value_mut(&mut self) -> &mut String {
        &mut self.rows[self.selected].value
    }

    pub(super) fn escape(&self) -> Edit {
        if self.page != Page::Editor && !self.rows.is_empty() {
            Edit::Back
        } else {
            Edit::Cancel
        }
    }

    fn edit(&mut self, edit: Edit) -> anyhow::Result<()> {
        match edit {
            Edit::Choose => self.page = Page::Fields,
            Edit::ChooseStatus | Edit::Status(_) => {
                ensure!(
                    self.rows
                        .get(self.selected)
                        .is_some_and(|row| row.field.name == "Status"),
                    "Choose status"
                );
                if let Edit::Status(choice) = edit {
                    ensure!(
                        !matches!(choice, Choice::Stage(_)) || self.page == Page::Stages,
                        "Choose status"
                    );
                    *self.value_mut() = choice.apply(self.value())?;
                    self.page = Page::Editor;
                } else {
                    self.page = Page::Stages;
                }
            }
            Edit::Back if !self.rows.is_empty() => self.page = Page::Editor,
            Edit::Add(i) => {
                let Some(&field) = FIELDS.get(i) else {
                    return Ok(());
                };
                self.selected = if let Some(old) = self.rows.iter().position(|r| r.field == field) {
                    old
                } else {
                    ensure!(
                        self.rows.len() < 128,
                        "Use the text editor for more than 128 fields"
                    );
                    // Examples are hints. Require a deliberate value for each
                    // new field, including removal flags and compression.
                    self.rows.push(Row {
                        field,
                        value: String::new(),
                    });
                    self.rows.len() - 1
                };
                self.page = Page::Editor;
            }
            Edit::Select(i) if i < self.rows.len() => self.selected = i,
            Edit::Remove if !self.rows.is_empty() => {
                self.rows.remove(self.selected);
                self.selected = self.selected.min(self.rows.len().saturating_sub(1));
                self.page = if self.rows.is_empty() {
                    Page::Fields
                } else {
                    Page::Editor
                };
            }
            Edit::Value(value) if !self.rows.is_empty() => *self.value_mut() = value.to_owned(),
            _ => {}
        }
        Ok(())
    }

    fn picker(&self, cx: &mut Context<Studio>) -> Div {
        let back = self.escape();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                row()
                    .flex_wrap()
                    .child(label("Choose field"))
                    .child(div().flex_1())
                    .child(command(
                        cx,
                        if self.rows.is_empty() {
                            "Cancel"
                        } else {
                            "Back"
                        },
                        back,
                        false,
                    )),
            )
            .child(
                row()
                    .gap_1()
                    .flex_wrap()
                    .children(FIELDS.iter().enumerate().map(|(i, field)| {
                        command(
                            cx,
                            field.name,
                            Edit::Add(i),
                            self.rows.iter().any(|r| r.field == *field),
                        )
                    })),
            )
    }

    fn editor(&self, studio: &Studio, cx: &mut Context<Studio>) -> Div {
        let selected = &self.rows[self.selected];
        let start = self.selected / PAGE * PAGE;
        let mut items = div().flex().flex_col().gap_1();
        for (offset, entry) in self.rows[start..].iter().take(PAGE).enumerate() {
            let i = start + offset;
            let active = self.selected == i;
            let preview = entry
                .value
                .chars()
                .take(64)
                .collect::<String>()
                .replace(['\r', '\n', '\t'], " ");
            items =
                items.child(
                    div()
                        .id(("change-row", i))
                        .rounded_md()
                        .px_2()
                        .py_1()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .bg(rgb(if active { 0x1e4648 } else { BASE }))
                        .hover(|s| s.bg(rgb(0x324657)))
                        .child(
                            div()
                                .text_color(rgb(if active { ACCENT } else { FG }))
                                .font_weight(FontWeight::MEDIUM)
                                .child(entry.field.name),
                        )
                        .child(div().truncate().text_color(rgb(MUTED)).child(
                            if preview.is_empty() {
                                "—".to_owned()
                            } else {
                                preview
                            },
                        ))
                        .on_click(cx.listener(move |studio, _, win, cx| {
                            studio.act(Action::Fields(Edit::Select(i)), win, cx)
                        })),
                );
        }
        let values: &[&'static str] = match selected.field.input {
            Input::Text => &[],
            Input::Flag => &["1", "0"],
            Input::Compression => CODECS,
        };
        let actions = div()
            .flex()
            .flex_col()
            .gap_2()
            .when(selected.field.name == "Status", |d| {
                d.child(Target::Change.controls(&selected.value, cx))
            })
            .when(!values.is_empty(), |d| {
                d.child(
                    row()
                        .gap_1()
                        .flex_wrap()
                        .children(values.iter().map(|&value| {
                            let on = value.eq_ignore_ascii_case(&selected.value)
                                || (value == "1" && selected.value.eq_ignore_ascii_case("true"))
                                || (value == "0" && selected.value.eq_ignore_ascii_case("false"));
                            command(cx, value, Edit::Value(value), on)
                        })),
                )
            })
            .when(values.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(MUTED))
                        .child(format!(
                            "{}   ·   {}",
                            tr("Example"),
                            if selected.field.name == "Status"
                                && selected.value.trim().starts_with('\'')
                            {
                                "'minecraft:full'"
                            } else {
                                selected.field.example
                            }
                        )),
                )
            })
            .child(command(cx, "Use fields", Edit::Use, true));
        let value = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .child(row().flex_wrap().child(label("VALUE")).when(
                selected.field.name == "Status",
                |d| {
                    d.child(div().flex_1()).child(command(
                        cx,
                        "Choose status",
                        Edit::ChooseStatus,
                        false,
                    ))
                },
            ))
            .child(studio.entry(cx, Field::ChangeValue))
            .child(actions);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                row()
                    .flex_wrap()
                    .child(label("CHANGE CHUNK DATA"))
                    .child(div().flex_1())
                    .child(command(cx, "Cancel", Edit::Cancel, false)),
            )
            .child(items)
            .when(self.rows.len() > PAGE, |d| {
                d.child(
                    row()
                        .flex_wrap()
                        .when(start > 0, |r| {
                            r.child(command(cx, "Previous", Edit::Select(start - 1), false))
                        })
                        .child(
                            div()
                                .flex_1()
                                .text_center()
                                .text_size(px(12.))
                                .child(format!(
                                    "{} / {}",
                                    start / PAGE + 1,
                                    self.rows.len().div_ceil(PAGE)
                                )),
                        )
                        .when(start + PAGE < self.rows.len(), |r| {
                            r.child(command(cx, "Next", Edit::Select(start + PAGE), false))
                        }),
                )
            })
            .child(
                row()
                    .flex_wrap()
                    .child(command(cx, "Add field", Edit::Choose, false))
                    .child(command(cx, "Remove field", Edit::Remove, false)),
            )
            .child(div().h(px(1.)).my_1().bg(rgb(EDGE)))
            .when(
                studio.count == 1 && Current::supports(selected.field.name),
                |d| d.child(studio.stored_value(selected.field.name, cx)),
            )
            .when(
                selected.field.name == "ForceBlend" || Row::blend_notice(&self.rows),
                |d| {
                    d.child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(0xf4c766))
                            .child(tr(BLEND_NOTICE)),
                    )
                },
            )
            .child(studio.reveal_input(value, Field::ChangeValue, &self.scroll))
    }

    pub(super) fn panel(
        &self,
        studio: &Studio,
        cx: &mut Context<Studio>,
    ) -> impl IntoElement + use<> {
        div()
            .id(match self.page {
                Page::Fields => "change-picker",
                Page::Stages => "change-stages",
                Page::Editor => "change-editor",
            })
            .overflow_y_scroll()
            .when(self.page == Page::Editor, |d| d.track_scroll(&self.scroll))
            .h_full()
            .w(px(panel_width()))
            .flex_none()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(EDGE))
            .p_4()
            .child(match self.page {
                Page::Fields => self.picker(cx),
                Page::Stages => Target::Change.stages(self.value(), cx),
                Page::Editor => self.editor(studio, cx),
            })
    }
}

fn command(
    cx: &mut Context<Studio>,
    name: &'static str,
    edit: Edit,
    on: bool,
) -> impl IntoElement + use<> {
    button(cx, name, Action::Fields(edit), on)
}

impl Studio {
    pub(super) fn fields(&mut self, edit: Edit) {
        let result = self.edit_fields(edit);
        match result {
            Ok(()) if !self.busy => {
                self.error = false;
                self.status = "Ready".into();
            }
            Err(error) => {
                self.error = true;
                if matches!(edit, Edit::Open)
                    && let Some(issue) = error.downcast_ref::<InvalidAssignment>()
                {
                    self.correct_assignment(issue.span.clone());
                    self.status = error_details::job_error(&error);
                } else if let Some(&InvalidRow(index)) = error.downcast_ref::<InvalidRow>()
                    && let Some(draft) = self.changes.as_mut()
                    && let Some(row) = draft.rows.get(index)
                {
                    let field = row.field;
                    draft.selected = index;
                    draft.page = Page::Editor;
                    self.status = if error.is::<DuplicateField>() {
                        error_details::job_error(&error)
                    } else {
                        self.edit(Field::ChangeValue);
                        format!(
                            "{}   ·   {}   ·   {}  {}\n{error:#}",
                            field.name,
                            tr("Invalid value"),
                            tr("Example"),
                            field.example
                        )
                    };
                } else if error.is::<mca_selector::changes::VersionConflict>() {
                    self.status = error_details::job_error(&error);
                } else {
                    let raw = format!("{error:#}");
                    let translated = tr(&raw);
                    self.status = if translated != raw {
                        format!("{translated}\n{raw}")
                    } else if matches!(edit, Edit::Open) && ui_language::current() != 0 {
                        format!(
                            "{}\n{raw}",
                            tr("Enter field=value pairs, separated by commas.")
                        )
                    } else {
                        raw
                    };
                }
            }
            _ => {}
        }
    }

    fn edit_fields(&mut self, edit: Edit) -> anyhow::Result<()> {
        match edit {
            Edit::Open => self.changes = Some(Draft::open(&self.tools.fields)?),
            Edit::Cancel => self.changes = None,
            Edit::UseCurrent => {
                if let Some(draft) = &self.changes
                    && draft.editing_value()
                {
                    let name = draft.rows[draft.selected].field.name;
                    let value = self.current_value(name).map(|value| {
                        // A noncanonical spelling can be intentional. Preserve
                        // the exact stored tag when copying it into the draft.
                        if name == "Status" {
                            format!("'{value}'")
                        } else {
                            value.to_owned()
                        }
                    });
                    if let (Some(value), Some(draft)) = (value, &mut self.changes) {
                        *draft.value_mut() = value;
                    }
                }
            }
            Edit::Use => {
                if let Some(draft) = &self.changes {
                    self.tools.fields = Row::command(&draft.rows, self.tools.force)?;
                    self.changes = None;
                }
            }
            _ => {
                if let Some(draft) = &mut self.changes {
                    draft.edit(edit)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn version_conflicts_leave_both_rows_editable(cx: &mut gpui::TestAppContext) {
        use mca_selector::changes::fields::{BLEND_CONFLICT, STATUS_CONFLICT};
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        for (locale, lang) in crate::language::LANGUAGES.iter().enumerate() {
            ui_language::set(locale);
            for (field, message) in [
                ("Status=full", STATUS_CONFLICT),
                ("FixStatus=1", STATUS_CONFLICT),
                ("ForceBlend=1", BLEND_CONFLICT),
            ] {
                let original = format!("{field},DataVersion=4317");
                view.update_in(cx, |s, win, cx| {
                    s.tools.fields.clone_from(&original);
                    s.act(Action::Fields(Edit::Open), win, cx);
                    s.act(Action::Fields(Edit::Select(1)), win, cx);
                    s.act(Action::Fields(Edit::Use), win, cx);
                    assert!(s.error && !s.busy && s.editing.is_none());
                    assert_eq!(s.status.lines().next(), Some(tr(message)), "{}", lang.code);
                    assert!(s.status.ends_with(message));
                    assert_eq!(s.tools.fields, original);
                    assert_eq!(s.changes.as_ref().unwrap().value(), "4317");
                    s.act(Action::Fields(Edit::Remove), win, cx);
                    assert_eq!(s.tools.fields, original);
                    s.act(Action::Fields(Edit::Use), win, cx);
                    assert!(!s.error && s.changes.is_none(), "{}", s.status);
                    assert_eq!(s.tools.fields, field);
                });
            }
        }
        ui_language::set(0);
    }

    #[test]
    fn status_choices_only_replace_the_active_status_row() -> anyhow::Result<()> {
        use mca_selector::query::syntax::STATUS_NAMES;
        let mut draft = Draft::open("LastUpdate=123")?;
        assert!(draft.edit(Edit::ChooseStatus).is_err());
        assert!(draft.edit(Edit::Status(Choice::Exact)).is_err());
        draft.edit(Edit::Add(
            FIELDS.iter().position(|f| f.name == "Status").unwrap(),
        ))?;
        assert!(draft.value().is_empty());
        draft.edit(Edit::ChooseStatus)?;
        assert!(!draft.editing_value());
        draft.edit(draft.escape())?;
        assert!(draft.editing_value() && draft.value().is_empty());
        draft.edit(Edit::Value("full"))?;
        draft.edit(Edit::Status(Choice::Exact))?;
        draft.edit(Edit::Status(Choice::Namespace))?;
        for (i, stage) in STATUS_NAMES.iter().enumerate() {
            draft.edit(Edit::ChooseStatus)?;
            draft.edit(Edit::Status(Choice::Stage(i)))?;
            assert_eq!(
                Row::command(&draft.rows, false)?,
                format!("LastUpdate=123,Status='minecraft:{stage}'")
            );
        }
        draft.edit(Edit::Value("'mod:custom'"))?;
        assert!(draft.edit(Edit::Status(Choice::Namespace)).is_err());
        assert_eq!(draft.value(), "'mod:custom'");
        Ok(())
    }

    #[test]
    fn commands_stay_in_the_draft_until_validated() -> anyhow::Result<()> {
        let find = |name| FIELDS.iter().position(|f| f.name == name).unwrap();
        let original = "InhabitedTime=1200";
        let mut draft = Draft::open(original)?;
        draft.edit(Edit::Choose)?;
        assert!(matches!(draft.escape(), Edit::Back));
        draft.edit(Edit::Add(find("DeleteEntities")))?;
        assert!(draft.value().is_empty());
        assert!(Row::command(&draft.rows, false).is_err());
        draft.edit(Edit::Value("1"))?;
        draft.edit(Edit::Add(find("InhabitedTime")))?;
        assert_eq!(draft.value(), "1200");
        assert_eq!(
            Row::command(&draft.rows, false)?,
            "InhabitedTime=1200,DeleteEntities=1"
        );
        draft.edit(Edit::Select(1))?;
        draft.edit(Edit::Remove)?;
        assert_eq!(Row::command(&draft.rows, false)?, original);
        draft.edit(Edit::Remove)?;
        assert!(draft.page == Page::Fields);
        assert!(matches!(draft.escape(), Edit::Cancel));
        Ok(())
    }
}
