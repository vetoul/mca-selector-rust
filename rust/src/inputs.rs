use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Field {
    Query,
    Radius,
    RuleValue,
    Changes,
    ChangeValue,
    Sections,
    Name,
    Value,
    BitWidth,
    TagIndex,
    Jump,
    MapColor,
    Hue(usize),
    Low,
    High,
    OverlayData,
}

pub(super) struct Editing {
    field: Field,
    original: String,
    cursor: usize,
    replace: bool,
}

impl Studio {
    fn text(&mut self, kind: Field) -> &mut String {
        match kind {
            Field::RuleValue => self.builder.as_mut().expect("open rule editor").value_mut(),
            Field::Query => &mut self.filter.query,
            Field::Radius => &mut self.filter.radius,
            Field::Changes => &mut self.tools.fields,
            Field::ChangeValue => self
                .changes
                .as_mut()
                .expect("open field editor")
                .value_mut(),
            Field::Sections => &mut self.tools.sections,
            Field::Name => &mut self.tags.name,
            Field::Value => &mut self.tags.value,
            Field::BitWidth => &mut self.tags.bits,
            Field::TagIndex => &mut self.tags.index,
            Field::OverlayData => &mut self.map.data,
            Field::Low => &mut self.map.low,
            Field::High => &mut self.map.high,
            Field::MapColor => &mut self.map.style.color,
            Field::Hue(i) => &mut self.map.hues.as_mut().expect("custom hues enabled")[i],
            Field::Jump => &mut self.map.jump,
        }
    }
    pub(super) fn edit(&mut self, field: Field) {
        let original = self.text(field).clone();
        self.editing = Some(Editing {
            field,
            cursor: original.len(),
            original,
            replace: true,
        });
    }
    pub(super) fn entry(&self, cx: &mut Context<Self>, kind: Field) -> impl IntoElement + use<> {
        let (id, value) = match kind {
            Field::RuleValue => (
                "rule-value",
                self.builder.as_ref().expect("open rule editor").value(),
            ),
            Field::Query => ("query", &self.filter.query),
            Field::Radius => ("radius", &self.filter.radius),
            Field::Changes => ("fields", &self.tools.fields),
            Field::ChangeValue => (
                "change-value",
                self.changes.as_ref().expect("open field editor").value(),
            ),
            Field::Sections => ("sections", &self.tools.sections),
            Field::Name => ("tag-name", &self.tags.name),
            Field::Value => ("tag-value", &self.tags.value),
            Field::BitWidth => ("tag-width", &self.tags.bits),
            Field::TagIndex => ("tag-index", &self.tags.index),
            Field::OverlayData => ("overlay-data", &self.map.data),
            Field::Low => ("low", &self.map.low),
            Field::High => ("high", &self.map.high),
            Field::Hue(i) => (
                if i == 0 { "low-hue" } else { "high-hue" },
                &self.map.hues.as_ref().expect("custom hues enabled")[i],
            ),
            Field::MapColor => ("low-detail-color", &self.map.style.color),
            Field::Jump => ("jump", &self.map.jump),
        };
        let active = self.editing.as_ref().filter(|v| v.field == kind);
        let mut text = value.clone();
        if let Some(edit) = active
            && !edit.replace
            && text.is_char_boundary(edit.cursor)
        {
            text.insert(edit.cursor, '│');
            if text[..edit.cursor].chars().count() > 24 {
                let start = text[..edit.cursor]
                    .char_indices()
                    .rev()
                    .nth(20)
                    .map(|(n, _)| n)
                    .unwrap_or(0);
                text.replace_range(..start, "…");
            }
        }
        let mut text = text.replace(['\r', '\n', '\t'], " ");
        if let Some((end, _)) = text.char_indices().nth(160) {
            text.truncate(end);
            text.push('…');
        }
        div()
            .id(id)
            .anchor_scroll(
                active
                    .filter(|_| kind != Field::Low)
                    .and(self.jump_anchor.clone()),
            )
            .on_click(cx.listener(move |this, _, win, cx| this.act(Action::Edit(kind), win, cx)))
            .cursor_text()
            .px_2()
            .py_2()
            .min_h(px(36.))
            .rounded_md()
            .bg(rgb(BASE))
            .border_1()
            .border_color(rgb(if active.is_some() { ACCENT } else { EDGE }))
            .font_family("Consolas")
            .text_size(px(13.))
            .child(
                div()
                    .truncate()
                    .when(active.is_some_and(|e| e.replace), |d| d.bg(rgb(0x265f69)))
                    .child(text),
            )
    }
    pub(super) fn type_key(&mut self, k: &Keystroke, win: &mut Window, cx: &mut Context<Self>) {
        let Some(mut edit) = self.editing.take() else {
            return;
        };
        let value = self.text(edit.field);
        let ctrl = k.modifiers.control;
        let pos = edit.cursor;
        let left = value[..pos]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
            .unwrap_or(0);
        let right = value[pos..]
            .chars()
            .next()
            .map_or(pos, |c| pos + c.len_utf8());
        match k.key.as_str() {
            "escape" => {
                *value = edit.original;
                return;
            }
            "enter" => {
                match edit.field {
                    Field::Query | Field::Radius => {
                        self.act(Action::Filter(filter_panel::Purpose::Select), win, cx)
                    }
                    Field::Changes => self.act(Action::Job(Command::Change), win, cx),
                    Field::MapColor
                    | Field::RuleValue
                    | Field::ChangeValue
                    | Field::Sections
                    | Field::Name => {}
                    Field::BitWidth => self.act(Action::Tag(Tool::Split(false)), win, cx),
                    Field::TagIndex => self.act(Action::Tag(Tool::Jump), win, cx),
                    Field::Value => {
                        if self.inspector.as_ref().is_some_and(Editor::can_set) {
                            self.act(Action::Tag(Tool::Set), win, cx)
                        }
                    }
                    Field::Low | Field::High | Field::Hue(_) | Field::OverlayData => {
                        self.act(Action::Map(Control::Apply), win, cx)
                    }
                    Field::Jump => self.act(Action::Map(Control::Go), win, cx),
                }
                return;
            }
            "a" if ctrl => {
                edit.replace = true;
                edit.cursor = value.len();
            }
            "c" | "x" if ctrl && edit.replace => {
                cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
                if k.key == "x" {
                    value.clear();
                    edit.cursor = 0;
                    edit.replace = false;
                }
            }
            "backspace" | "delete" => {
                if edit.replace {
                    value.clear();
                    edit.cursor = 0;
                } else if k.key == "backspace" {
                    value.drain(left..pos);
                    edit.cursor = left;
                } else {
                    value.drain(pos..right);
                }
                edit.replace = false;
            }
            "left" | "right" | "home" | "end" => {
                edit.cursor = match k.key.as_str() {
                    "left" if !edit.replace => left,
                    "right" if !edit.replace => right,
                    "home" | "left" => 0,
                    _ => value.len(),
                };
                edit.replace = false;
            }
            _ => {
                let input = if ctrl && k.key == "v" {
                    cx.read_from_clipboard().and_then(|i| i.text())
                } else if ctrl {
                    None
                } else if k.key == "space" {
                    Some(" ".into())
                } else {
                    k.key_char.clone()
                };
                if let Some(input) = input {
                    let existing = if edit.replace {
                        0
                    } else {
                        value.chars().count()
                    };
                    let multiline = matches!(
                        edit.field,
                        Field::Query | Field::Changes | Field::ChangeValue | Field::OverlayData
                    );
                    let max = if multiline { 65544 } else { 4096 };
                    if input.chars().take(max + 1).count() + existing > max {
                        self.status = format!("Input exceeds {max} characters");
                        self.error = true;
                        self.editing = Some(edit);
                        return;
                    }
                    if edit.replace {
                        value.clear();
                        edit.cursor = 0;
                        edit.replace = false;
                    }
                    let fragment: String = input
                        .chars()
                        .filter(|c| {
                            !c.is_control() || (multiline && matches!(c, '\n' | '\r' | '\t'))
                        })
                        .collect();
                    value.insert_str(edit.cursor, &fragment);
                    edit.cursor += fragment.len();
                }
            }
        }
        self.editing = Some(edit);
    }
}
