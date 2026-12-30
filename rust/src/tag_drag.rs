//! Insertion in a list uses the space before or after a row. The document
//! takes a final index, so account for removal of the source exactly once.
use super::*;
use std::time::Duration;

#[cfg(test)]
#[path = "tag_drag_tests.rs"]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Before,
    After,
    Inside,
}

impl Place {
    fn at(from: usize, row: usize, dy: f32, in_value: bool, compound: bool) -> Self {
        if compound {
            return Self::Inside;
        }
        // Java uses the top and bottom quarters for insertion. The center
        // of Index and Type keeps the direct move-to-row shortcut.
        if dy < -scroll::HEIGHT / 4. {
            Self::Before
        } else if dy > scroll::HEIGHT / 4. {
            Self::After
        } else if in_value {
            Self::Inside
        } else if from < row {
            Self::After
        } else {
            Self::Before
        }
    }

    fn target(self, from: usize, row: usize) -> DropTarget {
        if self == Self::Inside {
            return DropTarget::Inside(row);
        }
        let gap = row + usize::from(self == Self::After);
        DropTarget::Row(gap - usize::from(from < gap))
    }
}

impl Editor {
    pub(super) fn draggable_row(
        &self,
        index: usize,
        name: &str,
        compound: bool,
        nested: bool,
        cx: &mut Context<Studio>,
    ) -> Stateful<Div> {
        let id = ("tag", index);
        if self.packing.is_some() || self.marked.count > 1 {
            return row().id(id).cursor_pointer();
        }
        // Read the actual Value column after layout. The column moves on
        // narrow windows and the first visible index changes during a drag.
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let value = bounds.clone();
        let studio = cx.weak_entity();
        let position = move |drag: &DragTag, win: &Window| {
            let point = win.mouse_position();
            let area = value.get();
            Place::at(
                drag.index,
                index,
                f32::from(point.y - area.center().y),
                nested && point.x >= area.left() && point.x <= area.right(),
                compound,
            )
        };
        let cue = position.clone();
        let draggable = row()
            .on_children_prepainted(move |cells, _, _| {
                if let Some(last) = cells.last() {
                    bounds.set(*last);
                }
            })
            .id(id)
            .cursor(CursorStyle::OpenHand)
            .on_drag(
                DragTag {
                    revision: self.history.revision.clone(),
                    layer: self.layer,
                    path: self.path.clone(),
                    index,
                    name: name.to_owned(),
                    point: Point::default(),
                },
                move |drag, offset, win, cx| {
                    cx.new(|cx| drag.start(offset, studio.clone(), win, cx))
                },
            );
        if compound && !nested {
            return draggable;
        }
        draggable.drag_over::<DragTag>(move |style, drag, win, _| {
                let place = cue(drag, win);
                if index == drag.index
                    || matches!(place.target(drag.index, index), DropTarget::Row(i) if i == drag.index)
                {
                    return style;
                }
                match place {
                    Place::Before => style.border_t_2().border_color(rgb(ACCENT)),
                    Place::After => style.border_b_2().border_color(rgb(ACCENT)),
                    Place::Inside => style.bg(rgb(0x164342)).border_1().border_color(rgb(ACCENT)),
                }
            })
            .on_drop(cx.listener(move |s, drag: &DragTag, win, cx| {
                let target = position(drag, win).target(drag.index, index);
                s.drop_tag(drag, target, win, cx);
            }))
    }

    // Fill the spaces between rows only while dragging. The last strip
    // also covers the remainder of the scroll zone below a full page.
    pub(super) fn drop_gaps(
        &self,
        mut body: Stateful<Div>,
        count: usize,
        cx: &mut Context<Studio>,
    ) -> Stateful<Div> {
        for (i, index) in self.view.range(count).enumerate() {
            let gap = div()
                .id(("tag-gap", index))
                .absolute()
                .left_0()
                .right(px(scroll::RAIL))
                .top(px(i as f32 * scroll::STRIDE + scroll::HEIGHT));
            let gap = if i + 1 == self.view.capacity {
                gap.bottom_0()
            } else {
                gap.h(px(scroll::GAP))
            };
            body = body.child(
                gap.drag_over::<DragTag>(move |style, drag, _, _| {
                    match Place::After.target(drag.index, index) {
                        DropTarget::Row(to) if to != drag.index => {
                            style.border_t_2().border_color(rgb(ACCENT))
                        }
                        _ => style,
                    }
                })
                .on_drop(cx.listener(move |s, drag: &DragTag, win, cx| {
                    s.drop_tag(drag, Place::After.target(drag.index, index), win, cx);
                })),
            );
        }
        body
    }
}

impl DragTag {
    fn start(
        &self,
        offset: Point<Pixels>,
        studio: WeakEntity<Studio>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Native events stop when the pointer is stationary. Tie the timer
        // to the drag badge so an old drag cannot scroll the next document.
        cx.spawn_in(win, async move |badge, cx| {
            let mut last = 0;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(85))
                    .await;
                let keep = badge.update_in(cx, |drag, win, cx| {
                    if !cx.has_active_drag() {
                        return false;
                    }
                    studio
                        .update(cx, |s, cx| {
                            let Some(editor) = &s.inspector else {
                                return false;
                            };
                            if !drag.matches(editor)
                                || editor.draft.is_some()
                                || editor.prompt.is_some()
                                || editor.marked.count > 1
                            {
                                return false;
                            }
                            let edge = editor.view.edge(win.mouse_position());
                            // Allow a quick drop on the first or last row without
                            // moving the destination under the pointer.
                            if edge != 0 && edge == last {
                                s.scroll_tags(cx, |view, count| {
                                    Some(
                                        view.first
                                            .saturating_add_signed(edge)
                                            .min(count.saturating_sub(view.capacity)),
                                    )
                                });
                            }
                            last = edge;
                            true
                        })
                        .unwrap_or(false)
                });
                if keep.ok() != Some(true) {
                    break;
                }
            }
        })
        .detach();
        Self {
            point: offset + point(px(12.), px(10.)),
            ..self.clone()
        }
    }

    fn matches(&self, editor: &Editor) -> bool {
        self.layer == editor.layer
            && self.path == editor.path
            && editor.packing.is_none()
            && Rc::ptr_eq(&self.revision, &editor.history.revision)
    }
}
