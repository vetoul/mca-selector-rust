//! Region geometry for the clipboard overview. The selection is immutable
//! during a drag, but the visible portion changes at region boundaries.
use super::{Region, Selection};
use std::sync::{Arc, Weak};

// Store at most 1.5 MiB of vertical spans, never the 128-byte chunk masks.
const MAX_SPANS: usize = 131_072;
const MARGIN: i32 = 8;
type Span = [i32; 3]; // X, first Z, last Z (inclusive)

#[derive(Default)]
pub(super) struct Columns {
    source: Weak<Selection>,
    bounds: [i32; 4],
    spans: Vec<Span>,
}

impl Columns {
    pub(super) fn paint(
        &mut self,
        source: &Arc<Selection>,
        [left, top, right, bottom]: [i32; 4],
        paint: impl FnMut([i32; 4]),
    ) {
        let [x0, z0, x1, z1] = self.bounds;
        let mut tail = None;
        if self.source.as_ptr() != Arc::as_ptr(source)
            || left < x0
            || top < z0
            || right > x1
            || bottom > z1
        {
            // A small border lets consecutive drags share the scan. Clip
            // each column before merging across X, since clipping can make
            // neighboring spans match even when their full extents differ.
            let lo = Region(left - MARGIN, top - MARGIN);
            let hi = Region(right + MARGIN, bottom + MARGIN);
            let keys = source
                .regions
                .range(lo..=hi)
                .filter_map(move |(&r, _)| (lo.1..=hi.1).contains(&r.1).then_some(r));
            let mut runs = vertical(keys).peekable();
            self.spans.clear();
            self.spans.extend(runs.by_ref().take(MAX_SPANS));
            if runs.peek().is_none() {
                self.bounds = [lo.0, lo.1, hi.0, hi.1];
                self.source = Arc::downgrade(source);
            } else {
                // Stream the rest in order, never reuse an incomplete view.
                self.source = Weak::new();
                tail = Some(runs);
            }
        }
        let start = self.spans.partition_point(|s| s[0] < left);
        let end = self.spans.partition_point(|s| s[0] <= right);
        let visible = self.spans[start..end]
            .iter()
            .copied()
            .chain(tail.into_iter().flatten())
            .filter_map(|[x, a, b]| {
                ((left..=right).contains(&x) && b >= top && a <= bottom).then_some([
                    x,
                    a.max(top),
                    b.min(bottom),
                ])
            });
        rectangles(visible, paint);
    }
}

fn vertical(regions: impl Iterator<Item = Region>) -> impl Iterator<Item = Span> {
    let mut regions = regions.peekable();
    std::iter::from_fn(move || {
        let Region(x, top) = regions.next()?;
        let mut bottom = top;
        while regions.next_if_eq(&Region(x, bottom + 1)).is_some() {
            bottom += 1;
        }
        Some([x, top, bottom])
    })
}

fn rectangles(spans: impl Iterator<Item = Span>, mut paint: impl FnMut([i32; 4])) {
    let mut run: Option<[i32; 4]> = None;
    for [x, top, bottom] in spans {
        if let Some([_, start, right, end]) = &mut run
            && *right + 1 == x
            && *start == top
            && *end == bottom
        {
            *right = x;
            continue;
        }
        if let Some(done) = run.replace([x, top, x, bottom]) {
            paint(done);
        }
    }
    if let Some(done) = run {
        paint(done);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewport::Mask;

    #[test]
    fn overview_coalesces_rectangles_without_filling_holes() {
        use std::collections::BTreeSet;
        let square = (-128..128).flat_map(|x| (-128..128).map(move |z| Region(x, z)));
        let mut areas = Vec::new();
        rectangles(vertical(square.clone()), |rect| areas.push(rect));
        assert_eq!(areas, [[-128, -128, 127, 127]]);
        let sparse: BTreeSet<_> = square
            .filter(|&Region(x, z)| (x * x + z * z) % 31 > 3 && x != 9 && z != -60)
            .collect();
        let mut drawn = BTreeSet::new();
        rectangles(
            vertical(sparse.iter().copied()),
            |[left, top, right, bottom]| {
                for x in left..=right {
                    for z in top..=bottom {
                        assert!(drawn.insert(Region(x, z)), "regions drawn twice");
                    }
                }
            },
        );
        assert_eq!(drawn, sparse);
    }
    fn source(keys: impl Iterator<Item = Region>) -> Arc<Selection> {
        Arc::new(Selection {
            regions: keys.map(|r| (r, Mask::FULL.into())).collect(),
            ..Default::default()
        })
    }

    #[test]
    fn clipped_runs_match_fresh_scans_across_pans_and_clipboard_changes() {
        let mut cache = Columns::default();
        for stride in [5, 11] {
            let selection = source((-54..=54).flat_map(|x| {
                (-44..=44).filter_map(move |z| ((x * x + z) % stride != 0).then_some(Region(x, z)))
            }));
            for i in -45i32..=45 {
                let [l, t, r, b] = [i - 18, i / 2 - 9, i + 18, i / 2 + 9];
                let mut actual = Vec::new();
                cache.paint(&selection, [l, t, r, b], |rect| actual.push(rect));
                let keys = selection
                    .regions
                    .keys()
                    .copied()
                    .filter(|&Region(x, z)| (l..=r).contains(&x) && (t..=b).contains(&z));
                let mut expected = Vec::new();
                rectangles(vertical(keys), |rect| expected.push(rect));
                assert_eq!(actual, expected, "drag {i}, stride {stride}");
            }
            assert_eq!(Arc::strong_count(&selection), 1);
        }
    }

    #[test]
    fn clips_before_merging_and_drops_stale_columns() {
        let mut selection = source((0..4).flat_map(|x| (-x..=x + 3).map(move |z| Region(x, z))));
        let mut cache = Columns::default();
        let view = [0, 0, 3, 3];
        let mut actual = Vec::new();
        cache.paint(&selection, view, |rect| actual.push(rect));
        assert_eq!(actual, [[0, 0, 3, 3]]);
        assert_eq!(cache.spans.len(), 4);
        Arc::make_mut(&mut selection).regions.clear();
        cache.paint(&selection, view, |_| panic!("stale marker"));
        assert!(cache.spans.is_empty());
    }

    #[test]
    fn oversized_view_streams_every_span_in_order_on_repeated_draws() {
        let count = MAX_SPANS as i32 + 2;
        let selection = source((0..count).map(|z| Region(-4, 2 * z)));
        let mut cache = Columns::default();
        for _ in 0..2 {
            let mut n = 0;
            cache.paint(&selection, [-4, 0, -4, 2 * count], |area| {
                assert_eq!(area, [-4, 2 * n, -4, 2 * n]);
                n += 1;
            });
            assert_eq!(n, count);
            assert_eq!(cache.spans.len(), MAX_SPANS);
            assert!(cache.source.upgrade().is_none());
        }
    }
}
