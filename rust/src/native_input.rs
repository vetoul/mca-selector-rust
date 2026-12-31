//! GPUI delivers text (including dead keys and IME composition) through
//! the native input handler. KeyDown only handles commands and navigation.
use super::*;
use std::ops::Range;
use text_edit::{bytes, utf16};

impl Studio {
    fn send_text(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        compose: bool,
        selected: Option<Range<usize>>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut edit) = self.editing.take() else {
            return;
        };
        edit.column = None;
        let result = edit.buffer.insert(
            self.text(edit.field),
            range,
            &edit.field.input(text),
            edit.field.multiline(),
            compose,
            selected,
        );
        self.editing = Some(edit);
        self.input_result(result, win, cx);
    }
}

impl EntityInputHandler for Studio {
    fn text_for_range(
        &mut self,
        units: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let field = self.editing.as_ref()?.field;
        let text = self.field_value(field).1;
        let range = bytes(text, units);
        *adjusted = Some(utf16(text, range.clone()));
        Some(text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let edit = self.editing.as_ref()?;
        let caret = edit.buffer.caret;
        Some(UTF16Selection {
            range: utf16(self.field_value(edit.field).1, caret.range()),
            reversed: caret.head < caret.anchor,
        })
    }

    fn set_selected_text_range(
        &mut self,
        units: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.editing.as_ref() else {
            return;
        };
        let selection = Caret::select(bytes(self.field_value(edit.field).1, units));
        if let Some(edit) = &mut self.editing {
            edit.column = None;
            edit.buffer.caret = selection;
            cx.notify();
        }
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let edit = self.editing.as_ref()?;
        Some(utf16(
            self.field_value(edit.field).1,
            edit.buffer.marked.clone()?,
        ))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = &mut self.editing {
            edit.buffer.unmark();
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_text(range, text, false, None, w, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_text(range, text, true, selection, w, cx);
    }

    fn bounds_for_range(
        &mut self,
        units: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let edit = self.editing.as_ref()?;
        let range = bytes(self.field_value(edit.field).1, units);
        Some(edit.geometry.bounds(range).unwrap_or(bounds))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let edit = self.editing.as_ref()?;
        let text = self.field_value(edit.field).1;
        let pos = text.floor_char_boundary(edit.geometry.hit(point)?.min(text.len()));
        Some(text[..pos].encode_utf16().count())
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(
            self.field_value(self.editing.as_ref()?.field)
                .1
                .encode_utf16()
                .count(),
        )
    }

    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.editing.is_some()
    }
}
