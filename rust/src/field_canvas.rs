//! Draw only the visible part of long queries. Keep the shaped line for
//! hit testing and native composition windows, including fallback fonts.
use super::*;
use gpui::{Bounds, Pixels, ShapedLine, TextAlign, TextRun};
use std::{cell::RefCell, ops::Range, rc::Rc};

#[derive(Clone, Default)]
pub(super) struct Geometry(Rc<RefCell<Option<Line>>>);

struct Line {
    glyphs: ShapedLine,
    start: usize,
    origin: Point<Pixels>,
    height: Pixels,
}

impl Line {
    fn x(&self, pos: usize) -> Pixels {
        self.origin.x + self.glyphs.x_for_index(pos.saturating_sub(self.start))
    }
    fn bounds(&self, range: Range<usize>) -> Bounds<Pixels> {
        let x = self.x(range.start);
        Bounds::new(
            point(x, self.origin.y),
            size((self.x(range.end) - x).max(px(1.)), self.height),
        )
    }
}

impl Geometry {
    pub fn bounds(&self, range: Range<usize>) -> Option<Bounds<Pixels>> {
        self.0.borrow().as_ref().map(|line| line.bounds(range))
    }
    pub fn hit(&self, x: Pixels) -> Option<usize> {
        let current = self.0.borrow();
        let line = current.as_ref()?;
        Some(line.start + line.glyphs.closest_index_for_x(x - line.origin.x))
    }
}

// All display substitutions are one byte for one byte so indices inside
// scripts containing tabs or line endings still point to the source.
fn excerpt(text: &str, around: usize) -> (usize, SharedString) {
    let from = text[..around]
        .char_indices()
        .rev()
        .nth(127)
        .map_or(0, |(i, _)| i);
    let until = text[around..]
        .char_indices()
        .nth(128)
        .map_or(text.len(), |(i, _)| around + i);
    (
        from,
        text[from..until].replace(['\t', '\r', '\n'], " ").into(),
    )
}

pub(super) fn active_field(
    value: &str,
    edit: &Editing,
    focus: FocusHandle,
    view: Entity<Studio>,
) -> impl IntoElement + use<> {
    let caret = edit.buffer.caret;
    let selection = caret.range();
    let mark = edit.buffer.marked.clone();
    let geometry = edit.geometry.clone();
    let head = if selection == (0..value.len()) {
        0
    } else {
        caret.head.min(value.len())
    };
    let (start, text) = excerpt(value, value.floor_char_boundary(head));
    div().w_full().min_w_0().overflow_hidden().child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
                let run = TextRun {
                    len: text.len(),
                    font: font("Consolas"),
                    color: rgb(FG).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let glyphs = window.text_system().shape_line(text, px(13.), &[run], None);
                let x = glyphs.x_for_index(head - start);
                let scroll = (x - bounds.size.width + px(3.)).max(px(0.));
                let line = Line {
                    glyphs,
                    start,
                    origin: point(bounds.origin.x - scroll, bounds.origin.y),
                    height: bounds.size.height,
                };
                if !selection.is_empty() {
                    window.paint_quad(fill(line.bounds(selection.clone()), rgb(0x265f69)));
                }
                if let Err(e) =
                    line.glyphs
                        .paint(line.origin, line.height, TextAlign::Left, None, window, cx)
                {
                    eprintln!("Cannot draw text input: {e}");
                }
                if let Some(part) = mark {
                    let mut underline = line.bounds(part);
                    underline.origin.y += line.height - px(1.);
                    underline.size.height = px(1.);
                    window.paint_quad(fill(underline, rgb(ACCENT)));
                }
                if selection.is_empty() {
                    window.paint_quad(fill(line.bounds(selection), rgb(ACCENT)));
                }
                *geometry.0.borrow_mut() = Some(line);
            },
        )
        .w_full()
        .h(px(20.)),
    )
}

impl Studio {
    pub(super) fn field_press(
        &mut self,
        e: &MouseDownEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.editing.as_ref() else {
            return;
        };
        let Some(pos) = edit.geometry.hit(e.position.x) else {
            return;
        };
        let text = self.field_value(edit.field).1;
        let pos = text.floor_char_boundary(pos.min(text.len()));
        let mut caret = edit.buffer.caret;
        match e.click_count {
            1 => caret.go(pos, e.modifiers.shift),
            2 => caret = Caret::select(text_edit::word_at(text, pos)),
            _ => caret = Caret::select(0..text.len()),
        }
        if let Some(edit) = self.editing.as_mut() {
            edit.buffer.caret = caret;
            edit.buffer.marked = None;
            edit.dragging = e.click_count == 1;
        }
        win.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    pub(super) fn field_drag(
        &mut self,
        e: &MouseMoveEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = self.editing.as_ref().filter(|v| v.dragging) else {
            return;
        };
        let Some(pos) = edit.geometry.hit(e.position.x) else {
            return;
        };
        let text = self.field_value(edit.field).1;
        let pos = text.floor_char_boundary(pos.min(text.len()));
        if let Some(edit) = self.editing.as_mut() {
            edit.buffer.caret.go(pos, true);
        }
        win.notify_text_selection_changed(&self.focus);
        cx.notify();
    }

    pub(super) fn field_release(
        &mut self,
        _: &MouseUpEvent,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        if let Some(edit) = self.editing.as_mut() {
            edit.dragging = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::excerpt;
    #[test]
    fn preview_keeps_byte_positions_for_long_multiline_input() {
        let prefix = "🦀".repeat(20000);
        let text = format!("{prefix}я\r\n\t記");
        let (start, part) = excerpt(&text, prefix.len());
        assert_eq!(start, prefix.len() - 128 * 4);
        assert_eq!(&part[prefix.len() - start..], "я   記");
        assert_eq!(part.len(), text.len() - start);
    }
}
