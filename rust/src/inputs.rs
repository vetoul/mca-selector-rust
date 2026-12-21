use super::*;

#[path = "field_canvas.rs"]
mod field_canvas;
#[path = "native_input.rs"]
mod native_input;
#[path = "text_edit.rs"]
mod text_edit;

use field_canvas::Geometry;
use text_edit::{Buffer, Caret};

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
    ProcessThreads,
    WriteThreads,
    Highlight(usize),
    Hue(usize),
    Low,
    High,
    OverlayData,
}

impl Field {
    fn multiline(self) -> bool {
        matches!(
            self,
            Self::Query | Self::Changes | Self::ChangeValue | Self::OverlayData
        )
    }
}

pub(super) struct Editing {
    field: Field,
    original: String,
    buffer: Buffer,
    geometry: Geometry,
    dragging: bool,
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
            Field::ProcessThreads => &mut self.processing.process,
            Field::WriteThreads => &mut self.processing.write,
            Field::MapColor => &mut self.map.style.color,
            Field::Highlight(i) => &mut self.map.style.tints[i],
            Field::Hue(i) => &mut self.map.hues.as_mut().expect("custom hues enabled")[i],
            Field::Jump => &mut self.map.jump,
        }
    }

    pub(super) fn edit(&mut self, field: Field) {
        let original = self.text(field).clone();
        self.editing = Some(Editing {
            field,
            buffer: Buffer::selected(&original),
            original,
            geometry: Geometry::default(),
            dragging: false,
        });
    }

    fn field_value(&self, kind: Field) -> (&'static str, &String) {
        match kind {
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
            Field::ProcessThreads => ("process-threads", &self.processing.process),
            Field::WriteThreads => ("write-threads", &self.processing.write),
            Field::MapColor => ("low-detail-color", &self.map.style.color),
            Field::Highlight(i) => (
                ["chunk-tint", "region-tint", "paste-tint"][i],
                &self.map.style.tints[i],
            ),
            Field::Jump => ("jump", &self.map.jump),
        }
    }

    pub(super) fn entry(&self, cx: &mut Context<Self>, kind: Field) -> impl IntoElement + use<> {
        let (id, value) = self.field_value(kind);
        let active = self.editing.as_ref().filter(|v| v.field == kind);
        let mut field = div()
            .id(id)
            .anchor_scroll(
                active
                    .filter(|_| kind != Field::Low)
                    .and(self.jump_anchor.clone()),
            )
            .cursor_text()
            .min_w_0()
            .px_2()
            .py_2()
            .min_h(px(36.))
            .rounded_md()
            .bg(rgb(BASE))
            .border_1()
            .border_color(rgb(if active.is_some() { ACCENT } else { EDGE }))
            .font_family("Consolas")
            .text_size(px(13.));
        if let Some(edit) = active {
            field = field
                .on_mouse_down(MouseButton::Left, cx.listener(Self::field_press))
                .on_mouse_move(cx.listener(Self::field_drag))
                .on_mouse_up(MouseButton::Left, cx.listener(Self::field_release))
                .on_mouse_up_out(MouseButton::Left, cx.listener(Self::field_release))
                .child(field_canvas::active_field(
                    value,
                    edit,
                    self.focus.clone(),
                    cx.entity(),
                ));
        } else {
            let end = value
                .char_indices()
                .nth(160)
                .map_or(value.len(), |(i, _)| i);
            let mut text = value[..end].replace(['\r', '\n', '\t'], " ");
            if text.is_empty() && kind == Field::ProcessThreads {
                text = tr("Auto").into();
            }
            if end < value.len() {
                text.push('…');
            }
            field = field
                .on_click(
                    cx.listener(move |this, _, win, cx| this.act(Action::Edit(kind), win, cx)),
                )
                .child(div().truncate().child(text));
        }
        field
    }

    fn input_result(
        &mut self,
        result: Result<(), usize>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(max) = result {
            self.status =
                tr("Input exceeds {max} characters").replace("{max}", &formatted(max as u64));
            self.error = true;
        } else {
            win.notify_text_input_changed(&self.focus);
        }
        cx.notify();
    }

    fn submit(&mut self, field: Field, win: &mut Window, cx: &mut Context<Self>) {
        match field {
            Field::Query | Field::Radius => {
                self.act(Action::Filter(filter_panel::Purpose::Select), win, cx)
            }
            Field::Changes => {
                self.act(Action::Job(Command::Change(ChangeScope::Selected)), win, cx)
            }
            Field::ProcessThreads | Field::WriteThreads => {
                self.act(Action::Map(Control::SaveThreads), win, cx)
            }
            Field::MapColor
            | Field::Highlight(_)
            | Field::RuleValue
            | Field::ChangeValue
            | Field::Sections => {}
            Field::Name => {
                if self
                    .inspector
                    .as_ref()
                    .is_some_and(|e| e.rename_needed(&self.tags.name))
                {
                    self.act(Action::Tag(Tool::Rename), win, cx)
                }
            }
            Field::BitWidth => {
                let overlap = self.inspector.as_ref().is_some_and(Editor::overlap);
                self.act(Action::Tag(Tool::Split(overlap)), win, cx);
            }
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
    }

    pub(super) fn type_key(&mut self, k: &Keystroke, win: &mut Window, cx: &mut Context<Self>) {
        let Some(mut edit) = self.editing.take() else {
            return;
        };
        // Native composition owns Enter, Escape and navigation until committed.
        if edit.buffer.marked.is_some() {
            self.editing = Some(edit);
            return;
        }
        let value = self.text(edit.field);
        let ctrl = k.modifiers.control && !k.modifiers.alt;
        let shift = k.modifiers.shift;
        let buffer = &mut edit.buffer;
        let mut result = Ok(());
        let mut changed = false;
        match k.key.as_str() {
            "escape" => {
                *value = edit.original;
                return;
            }
            "enter" => {
                self.submit(edit.field, win, cx);
                return;
            }
            "a" if ctrl => buffer.caret = Caret::select(0..value.len()),
            "c" | "x" if ctrl => {
                let range = buffer.caret.range();
                if !range.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(value[range].to_owned()));
                    if k.key == "x" {
                        buffer.delete(value, false, false);
                        changed = true;
                    }
                }
            }
            "v" if ctrl => {
                if let Some(input) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    result =
                        buffer.insert(value, None, &input, edit.field.multiline(), false, None);
                    changed = true;
                }
            }
            "z" | "y" if ctrl => {
                buffer.history(value, k.key == "y" || shift);
                changed = true;
            }
            "backspace" | "delete" => {
                buffer.delete(value, k.key == "backspace", ctrl);
                changed = true;
            }
            "left" | "right" => buffer.caret.move_by(value, k.key == "left", ctrl, shift),
            "home" | "end" => buffer
                .caret
                .go(if k.key == "home" { 0 } else { value.len() }, shift),
            _ => {
                // Printable characters arrive from the OS via EntityInputHandler.
                self.editing = Some(edit);
                return;
            }
        }
        self.editing = Some(edit);
        if changed {
            self.input_result(result, win, cx);
        } else {
            win.notify_text_selection_changed(&self.focus);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Field, Studio};
    use gpui::{TestAppContext, VisualTestContext};
    use std::sync::Arc;

    #[gpui::test]
    fn edit_highlight_and_restore_with_escape(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let world = super::World::open(temp.path()).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.map.open = true;
            studio.map.structures = true;
            studio.map.section = super::super::map_controls::Section::Style;
            studio.edit(Field::Highlight(1));
            studio
        });
        let colors =
            |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.map.style.highlights());
        let original = colors(cx);
        cx.simulate_input("#4499CCB0");
        let updated = colors(cx);
        assert_eq!(updated.region, 0x4499ccb0);
        assert_eq!(updated.chunk, original.chunk);
        assert_eq!(updated.paste, original.paste);
        cx.simulate_keystrokes("escape");
        assert_eq!(colors(cx), original);
    }

    #[gpui::test]
    fn process_selection_and_unicode_through_the_window(cx: &mut TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir(temp.path().join("region")).unwrap();
        let world = super::World::open(temp.path()).unwrap();
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut studio = Studio::empty(None, window, cx);
            studio.world = Some(Arc::new(world));
            studio.filter.query = "InhabitedTime < 1200".into();
            studio.edit(Field::Query);
            studio
        });
        let query = |cx: &mut VisualTestContext| view.read_with(cx, |v, _| v.filter.query.clone());
        // Use the shaped text bounds so this works with different fonts and DPI.
        let range = view.read_with(cx, |v, _| {
            v.editing
                .as_ref()
                .unwrap()
                .geometry
                .bounds(16..20)
                .expect("visible query field")
        });
        let from = gpui::point(range.left(), range.center().y);
        let to = gpui::point(range.right(), range.center().y);
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, Default::default());
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Default::default());
        assert_eq!(
            view.read_with(cx, |v, _| v.editing.as_ref().unwrap().buffer.caret.range()),
            16..20
        );
        cx.simulate_keystrokes("7");
        assert_eq!(query(cx), "InhabitedTime < 7");
        cx.simulate_keystrokes("ctrl-z");

        cx.simulate_keystrokes("end ctrl-shift-left");
        cx.simulate_keystrokes("6 0 0 0");
        assert_eq!(query(cx), "InhabitedTime < 6000");
        // GPUI's simulated platform uses its own in-memory clipboard.
        cx.simulate_keystrokes("ctrl-shift-left ctrl-x");
        assert_eq!(query(cx), "InhabitedTime < ");
        cx.simulate_keystrokes("ctrl-v");
        assert_eq!(query(cx), "InhabitedTime < 6000");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("Biomes");
        assert_eq!(query(cx), "Biomes");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("森林🌳");
        assert_eq!(query(cx), "森林🌳");
        cx.simulate_keystrokes("backspace");
        assert_eq!(query(cx), "森林");
        cx.simulate_keystrokes("ctrl-z");
        assert_eq!(query(cx), "森林🌳");
        cx.simulate_keystrokes("ctrl-y");
        assert_eq!(query(cx), "森林");
        cx.simulate_keystrokes("escape");
        assert_eq!(query(cx), "InhabitedTime < 1200");
    }
}
