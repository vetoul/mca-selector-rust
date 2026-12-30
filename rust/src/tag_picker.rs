//! A new tag is a draft until Add succeeds. Keep the original row, text,
//! clipboard and undo position intact on cancellation or validation failure.
use super::*;

const TYPES: [[Tag; 4]; 3] = [
    [Tag::Byte, Tag::Short, Tag::Int, Tag::Long],
    [Tag::Float, Tag::Double, Tag::String, Tag::List],
    [Tag::Compound, Tag::ByteArray, Tag::IntArray, Tag::LongArray],
];

pub(super) struct Draft {
    target: tags::TagTarget,
    path: Vec<String>,
    after: Option<usize>,
    kind: Tag,
}

#[derive(PartialEq)]
enum Input {
    Number,
    Text,
    Length,
    None,
}

impl Input {
    fn for_tag(kind: Tag) -> Self {
        match kind {
            Tag::ByteArray | Tag::IntArray | Tag::LongArray => Self::Length,
            Tag::List | Tag::Compound | Tag::End => Self::None,
            Tag::String => Self::Text,
            _ => Self::Number,
        }
    }

    fn initial(&self) -> String {
        match self {
            Self::Number | Self::Length => "0".into(),
            _ => String::new(),
        }
    }
}

impl Draft {
    fn named(&self) -> bool {
        self.target.suggested_name.is_some()
    }

    fn has_value(&self) -> bool {
        Input::for_tag(self.kind) != Input::None
    }

    pub(super) fn step(&self, key: &str) -> Option<Tag> {
        if self.target.required.is_some() {
            return None;
        }
        let width = TYPES[0].len();
        let count = width * TYPES.len();
        let i = TYPES.iter().flatten().position(|&t| t == self.kind)?;
        let offset = match key {
            "left" => count - 1,
            "right" => 1,
            "up" => count - width,
            "down" => width,
            _ => return None,
        };
        let next = (i + offset) % count;
        Some(TYPES[next / width][next % width])
    }
}

impl Editor {
    pub(in crate::desktop) fn can_create(&self) -> bool {
        self.draft.is_none()
            && self.packing.is_none()
            && self.marked.count <= 1
            && self.doc.has_root(self.layer)
            && self.prompt != Some(Prompt::RemoveRoot)
    }

    pub(in crate::desktop) fn creation_has_value(&self) -> bool {
        self.draft.as_ref().is_some_and(Draft::has_value)
    }

    /// None means the type grid, the first stop in either direction.
    pub(in crate::desktop) fn creation_tab(
        &self,
        from: Option<Field>,
        reverse: bool,
    ) -> Option<Field> {
        let draft = self.draft.as_ref()?;
        let name = draft.named().then_some(Field::NewName);
        let value = draft.has_value().then_some(Field::NewValue);
        match (from, reverse) {
            (None, false) => name.or(value),
            (None, true) => value.or(name),
            (Some(Field::NewName), false) => value,
            (Some(Field::NewValue), true) => name,
            _ => None,
        }
    }

    pub(super) fn cancel_creation(&mut self, input: &mut Inputs) {
        self.draft = None;
        input.new_name = String::new();
        input.new_value = String::new();
    }

    pub(super) fn creation(&mut self, tool: Tool, input: &mut Inputs) -> Result<()> {
        match tool {
            Tool::New => {
                ensure!(self.can_create(), "Select a single row for this action");
                let (path, after) = self.paste_target()?;
                let target = self.doc.tag_target(self.layer, &path)?;
                let kind = target.required.unwrap_or(Tag::Int);
                input.new_name = target.suggested_name.clone().unwrap_or_default();
                input.new_value = Input::for_tag(kind).initial();
                self.prompt = None;
                self.draft = Some(Draft {
                    target,
                    path,
                    after,
                    kind,
                });
            }
            Tool::Choose(kind) => {
                let draft = self.draft.as_mut().context("No new tag")?;
                ensure!(
                    kind != Tag::End && draft.target.required.is_none_or(|t| t == kind),
                    tags::TagInputError::MixedList
                );
                let next = Input::for_tag(kind);
                if Input::for_tag(draft.kind) != next {
                    input.new_value = next.initial();
                }
                draft.kind = kind;
            }
            Tool::Create => {
                let draft = self.draft.as_ref().context("No new tag")?;
                let before = self.snapshot();
                let row = self.doc.create_tag(
                    self.layer,
                    &draft.path,
                    draft.after,
                    tags::NewTag {
                        kind: draft.kind,
                        name: &input.new_name,
                        input: &input.new_value,
                    },
                )?;
                self.history.record(before);
                if self.path != draft.path {
                    input.index.clear();
                    self.path.clone_from(&draft.path);
                }
                self.cancel_creation(input);
                self.view.invalidate();
                return self.apply(Tool::Row(row), input);
            }
            _ => anyhow::bail!("Finish adding the tag first"),
        }
        Ok(())
    }
}

impl Studio {
    pub(super) fn tag_picker(&self, draft: &Draft, cx: &mut Context<Self>) -> AnyElement {
        let mut path = format!("/{}", draft.path.join("/"));
        if let Some(after) = draft.after {
            path.push_str(&format!("  [{}]", after + 1));
        }
        let mut card = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_5()
            .w_full()
            .max_w(px(532.))
            .rounded_lg()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(EDGE))
            .child(
                row()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(19.))
                            .child(tr("New tag")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_right()
                            .text_color(rgb(MUTED))
                            .child(path),
                    ),
            )
            .child(label("TYPE").mt_1());
        if let Some(kind) = draft.target.required {
            card = card.child(div().text_color(rgb(ACCENT)).child(tags::type_name(kind)));
        } else {
            for types in TYPES {
                let mut line = row();
                for kind in types {
                    let name = tags::type_name(kind);
                    line = line.child(
                        caption_button(
                            cx,
                            name,
                            name.into(),
                            Action::Tag(Tool::Choose(kind)),
                            kind == draft.kind,
                        )
                        .flex_1(),
                    );
                }
                card = card.child(line);
            }
        }
        if draft.named() {
            card = card
                .child(label("NAME").mt_1())
                .child(self.entry(cx, Field::NewName));
        }
        if draft.has_value() {
            if let Some(max) = draft.target.array_limit(draft.kind, &self.tags.new_name) {
                card = card.child(
                    row().mt_1().child(label("Array length").flex_1()).child(
                        div()
                            .text_color(rgb(MUTED))
                            .text_size(px(12.))
                            .child(format!("0 … {}", formatted(max as u64))),
                    ),
                );
            } else {
                card = card.child(label("VALUE").mt_1());
            }
            card = card.child(self.entry(cx, Field::NewValue));
        }
        card = card.child(
            row()
                .mt_2()
                .child(
                    div()
                        .flex_1()
                        .text_color(rgb(MUTED))
                        .text_size(px(12.))
                        .child("Tab   ·   Ctrl+Enter"),
                )
                .child(button(cx, "Cancel", Action::Tag(Tool::Close), false))
                .child(button(cx, "Add", Action::Tag(Tool::Create), true).min_w(px(92.))),
        );
        div()
            .id("tag-picker")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_4()
            .child(row().justify_center().child(card))
            .into_any_element()
    }
}
