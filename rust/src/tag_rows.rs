//! Selection of numeric array indices, independent of the visible page.
//! A full array and a contiguous Shift selection each take one range.
use super::Value;
use std::ops::Range;

pub(super) fn numeric(value: &Value) -> bool {
    matches!(
        value,
        Value::ByteArray(_) | Value::IntArray(_) | Value::LongArray(_)
    )
}

#[derive(Clone, Copy)]
pub(in crate::desktop) enum Pick {
    Only,
    Extend,
    Toggle,
    All,
}

#[derive(Default)]
pub(super) struct Rows {
    pub ranges: Vec<Range<usize>>,
    pub count: usize,
    anchor: usize,
    parked: Option<usize>,
}

impl Rows {
    pub fn clear(&mut self) {
        self.ranges.clear();
        self.count = 0;
        self.parked = None;
    }

    /// Keep a single off-page row as an anchor for Shift/Ctrl, never an edit target.
    /// Return its index when paging back so the editor can reload the value.
    pub fn change_view(&mut self, visible: Range<usize>) -> Option<usize> {
        debug_assert!(self.count <= 1);
        if self.count == 1 {
            let index = self.ranges[0].start;
            self.clear();
            self.parked = Some(index);
        }
        self.parked.filter(|i| visible.contains(i))
    }

    pub fn contains(&self, index: usize) -> bool {
        let pos = self.ranges.partition_point(|r| r.end <= index);
        self.ranges.get(pos).is_some_and(|r| r.contains(&index))
    }

    pub fn select(&mut self, tool: Pick, index: usize, len: usize) -> Option<usize> {
        debug_assert!(index < len);
        if let Some(previous) = self.parked.take()
            && matches!(tool, Pick::Extend | Pick::Toggle)
        {
            self.toggle(previous);
            self.anchor = previous;
        }
        if self.count == 0 || !matches!(tool, Pick::Extend) {
            self.anchor = index;
        }
        if matches!(tool, Pick::Toggle) {
            self.toggle(index);
            if !self.contains(index) {
                let pos = self.ranges.partition_point(|r| r.end <= index);
                self.anchor = self
                    .ranges
                    .get(pos)
                    .map(|r| r.start)
                    .or_else(|| self.ranges.last().map(|r| r.end - 1))?;
            }
            return Some(self.anchor);
        }
        let range = if matches!(tool, Pick::All) {
            0..len
        } else {
            self.anchor.min(index)..self.anchor.max(index) + 1
        };
        self.ranges.clear();
        self.count = range.len();
        self.ranges.push(range);
        Some(index)
    }

    fn toggle(&mut self, index: usize) {
        let pos = self.ranges.partition_point(|r| r.end <= index);
        if self.ranges.get(pos).is_some_and(|r| r.contains(&index)) {
            let old = self.ranges.remove(pos);
            if index + 1 < old.end {
                self.ranges.insert(pos, index + 1..old.end);
            }
            if old.start < index {
                self.ranges.insert(pos, old.start..index);
            }
            self.count -= 1;
        } else {
            let mut range = index..index + 1;
            if self.ranges.get(pos).is_some_and(|r| r.start == range.end) {
                range.end = self.ranges.remove(pos).end;
            }
            if pos > 0 && self.ranges[pos - 1].end == index {
                self.ranges[pos - 1].end = range.end;
            } else {
                self.ranges.insert(pos, range);
            }
            self.count += 1;
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn range_storage_tracks_individual_toggles_and_large_selections() {
        let mut rows = Rows::default();
        let n = 268_435_456;
        rows.select(Pick::All, 0, n);
        assert_eq!(rows.count, n);
        assert_eq!(rows.ranges.len(), 1);
        assert_eq!(rows.select(Pick::Toggle, 5, n), Some(6));
        assert_eq!(rows.ranges, [0..5, 6..n]);
        rows.select(Pick::Toggle, 5, n);
        assert_eq!(rows.ranges.len(), 1);
        rows.select(Pick::Extend, 3, n);
        assert_eq!(rows.ranges[0], 3..6);
        rows.select(Pick::Extend, 12, n);
        assert_eq!(rows.ranges[0], 5..13);
        rows.clear();
        let mut expected = [false; 101];
        for i in (0..202).map(|i| i * 37 % 101) {
            expected[i] = !expected[i];
            let next = rows.select(Pick::Toggle, i, 101);
            assert_eq!(next.is_some(), expected.contains(&true));
            assert!(next.is_none_or(|k| expected[k]));
            assert_eq!(rows.count, expected.iter().filter(|&&v| v).count());
            assert!(rows.ranges.windows(2).all(|p| p[0].end < p[1].start));
            for (k, &expected) in expected.iter().enumerate() {
                assert_eq!(rows.contains(k), expected);
            }
        }
    }

    use super::super::{Editor, Studio, Tool};
    use gpui::{Modifiers, point, px};

    fn words(state: &Editor) -> Vec<i64> {
        let data = state.doc.get("region", &state.path).unwrap();
        let Value::LongArray(a) = data.as_ref() else {
            panic!("missing array")
        };
        a.to_vec()
    }

    pub(in crate::desktop::tag_editor) fn array_view(
        cx: &mut gpui::TestAppContext,
    ) -> (
        tempfile::TempDir,
        gpui::Entity<Studio>,
        &mut gpui::VisualTestContext,
    ) {
        use mca_selector::{fixture, selection::Selection, tags::Document, world::World};
        use std::sync::Arc;
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("sample");
        fixture::generate(&source, 1, true).unwrap();
        let world = World::open(&source).unwrap();
        let mut selection = Selection::default();
        selection.set(0, 0, true);
        let mut editor = Editor::new(Document::open(&world, &selection).unwrap());
        editor.path = ["sections", "0", "block_states", "data"]
            .map(String::from)
            .to_vec();
        let (view, cx) = cx.add_window_view(|win, cx| {
            let mut studio = Studio::empty(None, win, cx);
            studio.world = Some(Arc::new(world));
            studio.inspector = Some(editor);
            studio
        });
        (temp, view, cx)
    }

    #[gpui::test]
    fn off_page_rows_are_range_anchors_only(cx: &mut gpui::TestAppContext) {
        let (_world, view, cx) = array_view(cx);
        cx.simulate_keystrokes("home pagedown");
        for key in ["delete", "ctrl-x", "ctrl-c"] {
            cx.simulate_keystrokes(key);
            view.read_with(cx, |s, _| {
                let e = s.inspector.as_ref().unwrap();
                assert!(s.error && !e.dirty(), "{key} acted on a hidden row");
                assert!(e.selected.is_none() && !e.can_set());
                assert!(e.clipboard.is_none());
                assert_eq!(e.marked.count, 0);
                assert!(s.tags.index.is_empty() && s.tags.value.is_empty());
            });
        }
        cx.simulate_keystrokes("pageup");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.selected.as_deref(), Some("0"));
            assert!(e.can_set());
            assert_eq!(s.tags.value, format!("{}L", words(e)[0]));
        });
        cx.simulate_keystrokes("pagedown shift-down");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.marked.count, e.view.capacity + 1);
            assert_eq!(e.marked.ranges[0], 0..e.view.capacity + 1);
        });
        cx.simulate_keystrokes("home pagedown");
        for count in [2, 1] {
            cx.simulate_click(
                point(px(60.), px(254.)),
                Modifiers {
                    control: true,
                    ..Default::default()
                },
            );
            view.read_with(cx, |s, _| {
                let e = s.inspector.as_ref().unwrap();
                assert_eq!(e.marked.count, count);
                assert!(e.marked.contains(0));
                assert_eq!(e.marked.contains(e.view.capacity + 2), count == 2);
                assert_eq!(e.view.first, e.view.capacity * (count - 1));
                assert!(!s.error && !e.dirty());
            });
        }
        view.update(cx, |s, cx| {
            s.tags.bits = "5".into();
            s.tag_action(Tool::Split(true));
            cx.notify();
        });
        cx.simulate_keystrokes("home pagedown enter");
        view.read_with(cx, |s, _| {
            assert!(s.editing.is_none());
            assert!(!s.inspector.as_ref().unwrap().can_set());
        });
        cx.simulate_keystrokes("shift-down");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.marked.count, e.view.capacity + 1);
            assert!(e.can_set());
        });
    }

    #[gpui::test]
    fn array_picks_span_pages_without_overriding_text_shortcuts(cx: &mut gpui::TestAppContext) {
        let (_world, view, cx) = array_view(cx);
        let before = view.read_with(cx, |s, _| words(s.inspector.as_ref().unwrap()));
        cx.simulate_keystrokes("home shift-down");
        cx.simulate_click(
            point(px(60.), px(294.)),
            Modifiers {
                control: true,
                ..Default::default()
            },
        );
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(e.marked.ranges, [0..2, 3..4]);
        });
        cx.simulate_keystrokes("pagedown");
        cx.simulate_click(
            point(px(60.), px(254.)),
            Modifiers {
                shift: true,
                ..Default::default()
            },
        );
        let step = view.read_with(cx, |s, _| s.inspector.as_ref().unwrap().view.capacity);
        for key in ["delete", "ctrl-x", "ctrl-v", "insert"] {
            cx.simulate_keystrokes(key);
            view.read_with(cx, |s, _| {
                let e = s.inspector.as_ref().unwrap();
                assert!(s.error && !e.dirty(), "{}", s.status);
                assert_eq!(e.marked.count, step);
                assert_eq!(e.marked.ranges[0], 3..step + 3);
            });
        }
        cx.simulate_keystrokes("enter ctrl-a");
        cx.simulate_input("-47L");
        cx.simulate_keystrokes("enter");
        let mut after = before.clone();
        after[3..step + 3].fill(-47);
        view.read_with(cx, |s, _| {
            assert!(!s.error, "{}", s.status);
            assert_eq!(words(s.inspector.as_ref().unwrap()), after);
        });
        cx.simulate_keystrokes("ctrl-z");
        view.update(cx, |s, cx| {
            let e = s.inspector.as_ref().unwrap();
            assert_eq!(words(e), before);
            assert_eq!(e.marked.count, 0);
            s.tags.bits = "5".into();
            s.tag_action(Tool::Split(true));
            cx.notify();
        });
        cx.simulate_keystrokes("ctrl-a enter");
        cx.simulate_input("31");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |s, _| {
            let e = s.inspector.as_ref().unwrap();
            let changed = words(e);
            let layout = e.packing.unwrap();
            assert!(e.dirty() && !s.error, "{}", s.status);
            for i in 0..layout.count(&changed) {
                assert_eq!(layout.get(&changed, i).unwrap(), 31);
            }
        });
        cx.simulate_keystrokes("ctrl-z");
        view.read_with(cx, |s, _| {
            assert_eq!(words(s.inspector.as_ref().unwrap()), before)
        });
    }
}
