//! The tag list uses integer row positions so even a one-bit view of a
//! large LongArray can address every field. Only visible rows have elements.
use super::super::panel_scroll::Thumb;
use super::*;
use std::cell::OnceCell;
use std::ops::Range;

pub(super) const HEIGHT: f32 = 36.;
pub(super) const GAP: f32 = 4.;
pub(super) const RAIL: f32 = 14.;
pub(super) const STRIDE: f32 = HEIGHT + GAP;

pub(super) struct Table {
    pub first: usize,
    pub capacity: usize,
    keys: OnceCell<(usize, Vec<String>)>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    pending: f32,
    pub grab: Option<f32>,
}

impl Default for Table {
    fn default() -> Self {
        Self {
            first: 0,
            capacity: 10, // Until the first layout measures the available space.
            keys: OnceCell::new(),
            bounds: Default::default(),
            pending: 0.,
            grab: None,
        }
    }
}

impl Table {
    pub fn range(&self, count: usize) -> Range<usize> {
        self.first..(self.first + self.capacity).min(count)
    }

    // Hash-map ranks need a scan. Cache nearby names in both directions so
    // that one wheel step rarely has to scan the whole compound again.
    // List, array and packed indices are cheap to produce on demand.
    pub fn names(&self, root: &Value, count: usize) -> &[String] {
        let visible = self.range(count);
        let (start, names) = self.keys.get_or_init(|| {
            if matches!(root, Value::Compound(_)) {
                let margin = self.capacity.min(32) * 2;
                let start = self.first.saturating_sub(margin);
                let len = visible.end.saturating_add(margin).min(count) - start;
                (start, tags::keys(root, start, len))
            } else {
                (self.first, visible.clone().map(|i| i.to_string()).collect())
            }
        });
        &names[visible.start - start..visible.end - start]
    }

    pub fn invalidate(&mut self) {
        self.keys.take();
    }

    fn position(&mut self, first: usize) {
        self.first = first;
        if let Some((start, keys)) = self.keys.get()
            && (first < *start || first + self.capacity > start + keys.len())
        {
            self.invalidate();
        }
    }

    pub fn page(&mut self, step: isize) -> usize {
        self.pending = 0.;
        let delta = step.saturating_mul(self.capacity as isize);
        self.first.saturating_add_signed(delta)
    }

    pub fn reset(&mut self, first: usize) {
        self.keys.take();
        self.first = first;
        self.pending = 0.;
        self.grab = None;
    }

    pub fn reveal(&mut self, index: usize, count: usize) {
        let min = (index + 1).saturating_sub(self.capacity);
        self.position(
            self.first
                .clamp(min, index)
                .min(count.saturating_sub(self.capacity)),
        );
        self.pending = 0.;
    }

    fn wheel(&mut self, delta: ScrollDelta, count: usize) -> usize {
        let dy = f32::from(delta.pixel_delta(px(STRIDE)).y);
        if !dy.is_finite() || dy == 0. {
            return self.first;
        }
        let last = count.saturating_sub(self.capacity);
        self.pending -= dy;
        let rows = (self.pending / STRIDE).trunc() as isize;
        let next = self.first.saturating_add_signed(rows).min(last);
        self.pending %= STRIDE;
        if (next == 0 && self.pending < 0.) || (next == last && self.pending > 0.) {
            self.pending = 0.;
        }
        next
    }

    pub(super) fn edge(&self, pointer: Point<Pixels>) -> isize {
        let area = self.bounds.get();
        if !area.contains(&pointer) || pointer.x >= area.right() - px(RAIL) {
            return 0;
        }
        let y = f32::from(pointer.y - area.top());
        let bottom = self.capacity as f32 * STRIDE - GAP;
        let band = (bottom / 2.).min(24.);
        if y < band {
            -1
        } else if y > bottom - band {
            1
        } else {
            0
        }
    }

    fn thumb(&self, count: usize) -> Option<Thumb> {
        let view = f32::from(self.bounds.get().size.height);
        let limit = count.saturating_sub(self.capacity) as f32 * STRIDE;
        Thumb::new(view, limit, -(self.first as f32) * STRIDE)
    }

    fn track(&mut self, y: Pixels, count: usize) -> Option<usize> {
        let thumb = self.thumb(count)?;
        let y = f32::from(y - self.bounds.get().top());
        let grab = *self.grab.get_or_insert_with(|| thumb.grab(y));
        self.pending = 0.;
        let fraction = f64::from(thumb.fraction(y, grab));
        Some((fraction * count.saturating_sub(self.capacity) as f64).round() as usize)
    }
}

impl Editor {
    #[cfg(test)]
    pub(in crate::desktop) fn table_bounds(&self) -> Bounds<Pixels> {
        self.view.bounds.get()
    }

    pub(super) fn visible_selection(&self, root: &Value) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows(root)
            .iter()
            .position(|k| k == selected)
            .map(|i| self.view.first + i)
    }

    pub(super) fn scroll_to(&mut self, first: usize, input: &mut Inputs) -> Result<()> {
        let root = self.doc.get(self.layer, &self.path)?;
        let count = self.count(&root);
        let first = first.min(count.saturating_sub(self.view.capacity));
        if first == self.view.first {
            return Ok(());
        }
        let active = self.visible_selection(&root);
        self.view.position(first);
        let visible = self.view.range(count);
        if self.marked.count > 1 || active.is_some_and(|i| visible.contains(&i)) {
            return Ok(());
        }
        if let Some(index) = self.marked.change_view(visible) {
            return self.apply(Tool::Row(index), input);
        }
        if !matches!(root.as_ref(), Value::Compound(_)) {
            input.index.clear();
        }
        self.selected = None;
        input.name.clear();
        input.value.clear();
        Ok(())
    }

    // Resizing keeps the active edit visible, even when the header wraps.
    pub(in crate::desktop) fn fit_table(&mut self) {
        let h = f32::from(self.view.bounds.get().size.height);
        let capacity = (((h + GAP) / STRIDE) as usize).max(1);
        if h <= 0. || capacity == self.view.capacity {
            return;
        }
        let Ok(root) = self.doc.get(self.layer, &self.path) else {
            return;
        };
        let count = self.count(&root);
        let selected = self.visible_selection(&root);
        self.view.capacity = capacity;
        self.view
            .reset(self.view.first.min(count.saturating_sub(capacity)));
        if let Some(index) = selected {
            self.view.reveal(index, count);
        }
    }

    pub(super) fn table_body(&self, count: usize, cx: &mut Context<Studio>) -> Stateful<Div> {
        let bounds = self.view.bounds.clone();
        let thumb = self.view.thumb(count);
        let active = self.view.grab.is_some();
        div()
            .id("tag-table")
            .flex_1()
            .min_h_0()
            .relative()
            .overflow_hidden()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .pr(px(RAIL))
            .on_scroll(cx.listener(Studio::wheel_tags))
            .child(
                canvas(
                    move |area, win, _| {
                        if bounds.replace(area).size.height != area.size.height {
                            win.on_next_frame(|win, _| win.refresh());
                        }
                    },
                    |_, _, _, _| (),
                )
                .absolute()
                .size_full(),
            )
            .when_some(thumb, |body, thumb| {
                body.child(
                    div()
                        .id("tag-scrollbar")
                        .absolute()
                        .top_0()
                        .right_0()
                        .h_full()
                        .w(px(RAIL - 1.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff0c)))
                        .on_mouse_down(MouseButton::Left, cx.listener(Studio::start_tag_scroll))
                        .child(
                            div()
                                .absolute()
                                .top(px(thumb.top))
                                .left(px(4.))
                                .w(px(5.))
                                .h(px(thumb.height))
                                .rounded_full()
                                .bg(rgb(if active { ACCENT } else { 0x536477 })),
                        ),
                )
            })
    }
}

impl Studio {
    pub(super) fn scroll_tags(
        &mut self,
        cx: &mut Context<Self>,
        next: impl FnOnce(&mut Table, usize) -> Option<usize>,
    ) {
        // A wheel over the table must not clear unfinished text in the editor.
        if self.busy || self.editing.is_some() {
            return;
        }
        let Some(editor) = self.inspector.as_mut() else {
            return;
        };
        let Ok(root) = editor.doc.get(editor.layer, &editor.path) else {
            return;
        };
        let count = editor.count(&root);
        let dragging = editor.view.grab.is_some();
        let Some(first) = next(&mut editor.view, count) else {
            return;
        };
        if first == editor.view.first && dragging == editor.view.grab.is_some() {
            return;
        }
        if let Err(err) = editor.scroll_to(first, &mut self.tags) {
            self.error = true;
            self.status = error_details::job_error(&err);
        }
        cx.notify();
    }

    fn wheel_tags(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.scroll_tags(cx, |view, count| Some(view.wheel(event.delta, count)));
    }

    fn start_tag_scroll(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll_tags(cx, |view, count| {
            view.grab = None;
            view.track(event.position.y, count)
        });
    }

    pub(super) fn drag_tag_scroll(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.end_tag_scroll(cx);
        } else {
            self.scroll_tags(cx, |view, count| {
                view.grab?;
                view.track(event.position.y, count)
            });
        }
    }

    pub(super) fn end_tag_scroll(&mut self, cx: &mut Context<Self>) {
        if self
            .inspector
            .as_mut()
            .and_then(|e| e.view.grab.take())
            .is_some()
        {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compound(n: usize) -> Value {
        Value::Compound(
            (0..n)
                .rev()
                .map(|i| (format!("entry{i:06}"), Value::Int(i as i32)))
                .collect(),
        )
    }

    #[test]
    fn scrolling_compound_tracks_exact_names_with_bounded_lookahead() {
        let root = compound(4096);
        let mut view = Table::default();
        for start in [0, 1, 40, 41, 20, 0, 4086, 4080, 2048, 2047] {
            view.position(start);
            let labels = view.names(&root, 4096);
            for (i, key) in labels.iter().enumerate() {
                assert_eq!(key, &format!("entry{:06}", start + i));
            }
            assert_eq!(labels.len(), view.capacity);
            assert!(view.keys.get().unwrap().1.len() <= 5 * view.capacity);
        }
        let before = view.keys.get().unwrap().1.as_ptr();
        view.position(2046);
        assert_eq!(view.keys.get().unwrap().1.as_ptr(), before);
        view.invalidate();
        assert!(view.keys.get().is_none());
    }

    #[test]
    #[ignore = "times scrolling a large compound"]
    fn time_compound_row_windows() {
        const SIZE: usize = 65_536;
        let root = compound(SIZE);
        let mut samples = [Vec::new(), Vec::new()];
        for round in 0..7 {
            for mode in [round % 2, 1 - round % 2] {
                let mut view = Table {
                    capacity: 20,
                    ..Default::default()
                };
                let start = std::time::Instant::now();
                for first in 30_000..30_128 {
                    let fresh;
                    let labels = if mode == 0 {
                        fresh = tags::keys(&root, first, view.capacity);
                        fresh.as_slice()
                    } else {
                        view.position(first);
                        view.names(&root, SIZE)
                    };
                    let labels = std::hint::black_box(labels);
                    assert_eq!(labels.len(), 20);
                    assert_eq!(labels[0], format!("entry{first:06}"));
                }
                if round > 0 {
                    samples[mode].push(start.elapsed());
                }
            }
        }
        for (name, mut times) in ["fresh", "cached"].into_iter().zip(samples) {
            times.sort();
            println!(
                "{name} median for 128 one-row steps: {:?}",
                (times[2] + times[3]) / 2
            );
        }
    }

    #[test]
    fn packed_fields_above_float_precision_keep_their_exact_indices() {
        let mut view = Table::default();
        let count = (1 << 28) + 23;
        view.reveal(count - 1, count);
        assert_eq!(view.range(count), count - 10..count);
        let up = ScrollDelta::Lines(point(0., 1.));
        assert_eq!(view.wheel(up, count), count - 11);
        view.bounds.set(Bounds::new(
            point(px(0.), px(102.)),
            size(px(470.), px(400.)),
        ));
        assert_eq!(view.track(px(110.), count), Some(0));
        assert_eq!(view.track(px(520.), count), Some(count - 10));
        assert!(view.track(px(300.), count).unwrap().abs_diff(count / 2) < count / 20);
        assert_eq!(
            view.wheel(ScrollDelta::Lines(point(0., f32::NAN)), count),
            view.first
        );
    }

    #[gpui::test]
    fn resizing_at_the_last_row_keeps_the_active_edit_visible(cx: &mut TestAppContext) {
        let (_tmp, view, cx) = super::super::array::tests::array_view(cx);
        cx.simulate_keystrokes("end enter ctrl-a");
        cx.simulate_input("6412");
        view.update(cx, |s, _| {
            let editor = s.inspector.as_mut().unwrap();
            let root = editor.doc.get(editor.layer, &editor.path).unwrap();
            let count = editor.count(&root);
            let last = (count - 1).to_string();
            for capacity in [7, 21, 4, 32] {
                let mut bounds = editor.view.bounds.get();
                bounds.size.height = px(STRIDE * capacity as f32 - GAP);
                editor.view.bounds.set(bounds);
                editor.fit_table();
                assert_eq!(editor.view.capacity, capacity);
                assert_eq!(editor.view.first, count - capacity);
                assert_eq!(editor.selected.as_ref(), Some(&last));
                let root = editor.doc.get(editor.layer, &editor.path).unwrap();
                assert_eq!(editor.rows(&root).last(), Some(&last));
                assert_eq!(s.tags.value, "6412");
                assert!(s.editing.is_some() && !editor.dirty());
            }
        });
    }

    #[gpui::test]
    fn wheel_and_track_select_absolute_rows_and_protect_drafts(cx: &mut TestAppContext) {
        let (_temp, view, cx) = super::super::array::tests::array_view(cx);
        cx.simulate_keystrokes("home down");
        let (area, count, visible) = view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            (
                e.view.bounds.get(),
                e.count(&e.doc.get(e.layer, &e.path).unwrap()),
                e.view.capacity,
            )
        });
        assert!(
            area.size.height > px(36.) && visible >= 3 && visible < count,
            "{area:?}"
        );
        let wheel = |cx: &mut VisualTestContext, delta| {
            cx.simulate_event(ScrollEvent {
                position: area.center(),
                delta,
                ..Default::default()
            });
        };
        let first = |cx: &mut VisualTestContext| {
            view.read_with(cx, |s, _| s.inspector.as_ref().unwrap().view.first)
        };
        let pixels = |y| ScrollDelta::Pixels(point(px(0.), px(y)));
        let lines = |y| ScrollDelta::Lines(point(0., y));
        wheel(cx, pixels(-15.));
        assert_eq!(first(cx), 0);
        wheel(cx, pixels(-25.));
        assert_eq!(first(cx), 1);
        cx.simulate_keystrokes("enter ctrl-a");
        cx.simulate_input("5143");
        wheel(cx, lines(-4.));
        assert_eq!(first(cx), 1);
        view.read_with(cx, |s, _| assert_eq!(s.tags.value, "5143"));
        cx.simulate_keystrokes("escape");
        wheel(cx, lines(-4.));
        assert_eq!(first(cx), 5);
        cx.simulate_keystrokes("delete");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert!(s.error && !e.dirty() && !e.can_set());
        });
        let row = point(area.left() + px(24.), area.top() + px(STRIDE * 2. + 16.));
        cx.simulate_click(
            row,
            Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.marked.ranges.len(), 1);
            assert_eq!(e.marked.ranges[0], 1..8);
            assert_eq!(s.tags.index, "7");
        });
        let rail = point(area.right() - px(6.), area.top() + px(14.));
        cx.simulate_mouse_down(rail, MouseButton::Left, Default::default());
        let end = point(area.right() - px(40.), area.bottom());
        cx.simulate_mouse_move(end, MouseButton::Left, Default::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
        assert_eq!(first(cx), count - visible);
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.marked.ranges.len(), 1);
            assert_eq!(e.marked.ranges[0], 1..8);
            assert!(e.view.grab.is_none());
            assert_eq!(e.rows(&e.doc.get(e.layer, &e.path).unwrap()).len(), visible);
        });
        cx.simulate_click(row, Default::default());
        view.read_with(cx, |s, _| {
            assert_eq!(s.tags.index, (count - visible + 2).to_string())
        });
        wheel(cx, lines(1.));
        assert_eq!(first(cx), count - visible - 1);
        cx.simulate_keystrokes("end");
        assert_eq!(first(cx), count - visible);
        wheel(cx, pixels(-31.));
        wheel(cx, pixels(40.));
        assert_eq!(first(cx), count - visible - 1);
    }
}
