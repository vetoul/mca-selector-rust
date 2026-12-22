//! Shape only the visible rows of long queries and keep their glyphs for
//! hit testing and native composition windows, including fallback fonts.
use super::*;
use gpui::{Bounds, Pixels, ShapedLine, TextAlign, TextRun};
use std::{cell::RefCell, ops::Range, rc::Rc};

#[derive(Clone, Default)]
pub(super) struct Geometry {
    lines: Rc<RefCell<Vec<Line>>>,
    last_view: Rc<Cell<Option<(Caret, Pixels, Pixels)>>>,
}

struct Line {
    glyphs: ShapedLine,
    row: Range<usize>,
    start: usize,
    origin: Point<Pixels>,
    height: Pixels,
}

impl Line {
    fn overlaps(&self, range: &Range<usize>) -> bool {
        !range.is_empty() && range.start <= self.row.end && range.end > self.row.start
    }
    fn x(&self, pos: usize) -> Pixels {
        self.origin.x
            + self
                .glyphs
                .x_for_index(pos.saturating_sub(self.start).min(self.glyphs.len()))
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
    // Reposition only on focus, a caret change or a layout change. Between
    // edits the user can scroll away, even while the caret is blinking.
    pub fn reveal(
        &self,
        panel: &ScrollHandle,
        caret: Caret,
        field: Bounds<Pixels>,
        controls: Option<(Bounds<Pixels>, Bounds<Pixels>)>,
        win: &mut Window,
    ) {
        let view = panel.bounds();
        if view.size.height <= px(0.) {
            return;
        }
        let (target, margin) = if let Some((heading, actions)) = controls {
            // Choose the most complete group that fits, accounting for
            // translated headings that wrap onto a second line.
            let run = field.union(&actions);
            let group = heading.union(&run);
            let target = [group, run]
                .into_iter()
                .find(|b| b.size.height + px(8.) <= view.size.height)
                .unwrap_or(field);
            (target, px(4.))
        } else {
            (field, px(10.))
        };
        let state = (caret, target.size.height, view.size.height);
        if self.last_view.replace(Some(state)) == Some(state) {
            return;
        }
        let shift = if target.top() - margin < view.top() {
            view.top() - target.top() + margin
        } else if target.bottom() + margin > view.bottom() {
            if controls.is_some() {
                view.top() - target.top() + margin
            } else {
                view.bottom() - target.bottom() - margin
            }
        } else {
            return;
        };
        let at = panel.offset();
        let y = (at.y + shift).clamp(-panel.max_offset().y, px(0.));
        if y != at.y {
            panel.set_offset(point(at.x, y));
            win.on_next_frame(|win, _| win.refresh());
        }
    }

    pub fn bounds(&self, range: Range<usize>) -> Option<Bounds<Pixels>> {
        let lines = self.lines.borrow();
        let line = lines
            .iter()
            .find(|line| (line.row.start..=line.row.end).contains(&range.start))
            .or_else(|| lines.iter().find(|line| line.overlaps(&range)))?;
        Some(line.bounds(range.start..range.end.min(line.row.end)))
    }
    pub fn hit(&self, pos: Point<Pixels>) -> Option<usize> {
        let lines = self.lines.borrow();
        let line = lines
            .iter()
            .find(|line| pos.y < line.origin.y + line.height)
            .or_else(|| lines.last())?;
        let x = pos.x - line.origin.x;
        let mut offset = line.glyphs.closest_index_for_x(x);
        // GPUI returns the end immediately past the final glyph's origin
        // on longer lines. Split that glyph at its midpoint, too.
        if offset == line.glyphs.len()
            && let Some(last) = line.glyphs.index_for_x(x)
            && x - line.glyphs.x_for_index(last) <= line.glyphs.width - x
        {
            offset = last;
        }
        Some(line.start + offset)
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

fn run(len: usize, color: u32) -> TextRun {
    TextRun {
        len,
        font: font("Consolas"),
        color: rgb(color).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

pub(super) fn active_field(
    value: &str,
    edit: &Editing,
    script: bool,
    focus: FocusHandle,
    view: Entity<Studio>,
    panel: Option<ScrollHandle>,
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
    let first = geometry
        .lines
        .borrow()
        .first()
        .map_or(0, |line| line.row.start);
    let rows = text_lines::visible(value, head, first);
    let height = px(20.);
    let total = height * rows.len() as f32;
    let colors = script.then(|| {
        let mut colors = edit.colors.borrow_mut();
        colors.update(value);
        colors
    });
    let numbers = colors.as_ref().map(|colors| {
        let first_line = colors.line(rows[0].start);
        let digits = (first_line + rows.len() - 1).ilog10() + 1;
        div()
            .flex_none()
            .pr_1()
            .mr_1()
            .border_r_1()
            .border_color(rgb(EDGE))
            .w(px(8. * digits as f32 + 7.))
            .text_size(px(11.))
            .line_height(height)
            .text_right()
            .children(rows.iter().enumerate().map(|(index, row)| {
                let current = (row.start..=row.end).contains(&head) && selection.is_empty();
                div()
                    .h(height)
                    .text_color(rgb(if current { ACCENT } else { MUTED }))
                    .child((first_line + index).to_string())
            }))
    });
    let visible: Vec<_> = rows
        .into_iter()
        .map(|row| {
            let local = head.saturating_sub(row.start).min(row.len());
            let cursor = (row.start..=row.end).contains(&head);
            let (offset, text) = excerpt(&value[row.clone()], if cursor { local } else { 0 });
            let start = row.start + offset;
            let runs = if let Some(colors) = &colors
                && !text.is_empty()
            {
                colors
                    .runs(start..start + text.len())
                    .map(|(n, color)| run(n, color))
                    .collect::<Vec<_>>()
            } else {
                vec![run(text.len(), FG)]
            };
            (row, start, text, cursor, runs)
        })
        .collect();
    let reveal = geometry.clone();
    // Clip the horizontally scrolling text separately from the fixed gutter.
    div().flex().w_full().min_w_0().children(numbers).child(
        div().flex_1().min_w_0().overflow_hidden().child(
            canvas(
                move |bounds, win, _| {
                    if let Some(panel) = panel {
                        reveal.reveal(&panel, caret, bounds, None, win);
                    }
                },
                move |bounds, _, window, cx| {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, view), cx);
                    let mut lines = geometry.lines.borrow_mut();
                    lines.clear();
                    for (index, (row, start, text, cursor, runs)) in visible.into_iter().enumerate()
                    {
                        let glyphs = window.text_system().shape_line(text, px(13.), &runs, None);
                        let scroll = if cursor {
                            let x = glyphs.x_for_index(head - start);
                            (x - bounds.size.width + px(3.)).max(px(0.))
                        } else {
                            px(0.)
                        };
                        let line = Line {
                            glyphs,
                            start,
                            row,
                            origin: point(
                                bounds.origin.x - scroll,
                                bounds.origin.y + height * index as f32,
                            ),
                            height,
                        };
                        if line.overlaps(&selection) {
                            let mut area = line.bounds(selection.clone());
                            if selection.end > line.row.end {
                                // Include the selected line break on empty rows too.
                                area.size.width += px(5.);
                            }
                            window.paint_quad(fill(area, rgb(0x265f69)));
                        }
                        if let Err(e) = line.glyphs.paint(
                            line.origin,
                            line.height,
                            TextAlign::Left,
                            None,
                            window,
                            cx,
                        ) {
                            eprintln!("Cannot draw text input: {e}");
                        }
                        if let Some(part) = &mark
                            && line.overlaps(part)
                        {
                            let mut underline = line.bounds(part.clone());
                            underline.origin.y += line.height - px(1.);
                            underline.size.height = px(1.);
                            window.paint_quad(fill(underline, rgb(ACCENT)));
                        }
                        if cursor && selection.is_empty() {
                            window.paint_quad(fill(line.bounds(selection.clone()), rgb(ACCENT)));
                        }
                        lines.push(line);
                    }
                },
            )
            .w_full()
            .h(total),
        ),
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
        let Some(pos) = edit.geometry.hit(e.position) else {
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
            edit.column = None;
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
        let Some(pos) = edit.geometry.hit(e.position) else {
            return;
        };
        let text = self.field_value(edit.field).1;
        let pos = text.floor_char_boundary(pos.min(text.len()));
        if let Some(edit) = self.editing.as_mut() {
            edit.column = None;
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
