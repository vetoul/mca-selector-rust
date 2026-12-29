//! Optional pointer edits over every CSV position, including missing terrain.
//! The live count and world operations still use only generated chunks.
use super::{ChunkRect, Mask, Rect, Region, Selection, SelectionEdit};

/// A zoomed-out viewport can span trillions of missing regions. Bound
/// a single edit before enumerating keys or retaining a brush path.
pub(super) const LIMIT: usize = 262_144;
pub const TOO_LARGE: &str = "Selection out of range. Zoom in or select a smaller area.";

pub(super) fn valid(cell: (i32, i32)) -> bool {
    Region::new(cell.0 >> 5, cell.1 >> 5).is_ok()
}

impl Rect {
    pub fn finish_positions(self, base: &Selection) -> Result<Option<SelectionEdit>, &'static str> {
        let (x0, z0, x1, z1) = self.bounds();
        let first = Region(x0 >> 5, z0 >> 5);
        let last = Region(x1 >> 5, z1 >> 5);
        let rect = ChunkRect::new(x0, z0, x1, z1);
        let bits = |r| if self.whole { Mask::FULL } else { rect.mask(r) };
        let area =
            (u64::from(first.0.abs_diff(last.0)) + 1) * (u64::from(first.1.abs_diff(last.1)) + 1);
        let sweep = area >= base.regions.len().div_ceil(2) as u64;
        if self.add == base.inverted {
            // Erasing raw bits can only affect existing keys. An arbitrarily
            // large empty rectangle never needs a dense scan.
            let keys = base
                .regions
                .range(first..=last)
                .filter(|(r, _)| (first.1..=last.1).contains(&r.1))
                .map(|(&r, _)| (r, bits(r)));
            return Ok(SelectionEdit::drag(base, self.add, keys, sweep));
        }
        if area > LIMIT as u64 || !valid(self.start) || !valid(self.end) {
            return Err(TOO_LARGE);
        }
        let keys = (first.0..=last.0).flat_map(|x| {
            (first.1..=last.1).map(move |z| {
                let r = Region(x, z);
                (r, bits(r))
            })
        });
        Ok(SelectionEdit::drag(base, self.add, keys, sweep))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewport::Stroke;
    use mca_selector::world::World;
    use std::sync::Arc;

    fn one_chunk() -> World {
        let mut present = Mask::default();
        present.set(0, true);
        World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            revision: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 1,
            regions: [(Region(0, 0), present)].into(),
        }
    }

    #[test]
    fn empty_positions_match_java_rectangles_and_brush_strokes() {
        let world = one_chunk();
        for whole in [false, true] {
            for add in [true, false] {
                for inverted in [true, false] {
                    let mut base = Selection {
                        inverted,
                        ..Default::default()
                    };
                    for x in 0..2 {
                        base.set_mask(Region(x, 0), if add { Mask::default() } else { Mask::FULL });
                    }
                    let rect = Rect {
                        start: (63, 0),
                        end: (0, 0),
                        whole,
                        add,
                    };
                    let mut brush = Stroke::positions(rect.start, whole, add, &world);
                    brush.extend(rect.end, &world);
                    for mut edit in [
                        rect.finish_positions(&base).unwrap().unwrap(),
                        brush.finish(&base).unwrap(),
                    ] {
                        let mut current = Arc::new(base.clone());
                        let mut count = world.count_selected(&current);
                        edit.swap(&mut current, &mut count, Some(&world));
                        assert_eq!(count, u64::from(add));
                        let mut selected = 0;
                        for z in 0..32 {
                            for x in 0..64 {
                                let actual = current.contains(x, z);
                                assert_eq!(actual, add == (whole || z == 0));
                                selected += usize::from(actual);
                            }
                        }
                        let covered = if whole { 2048 } else { 64 };
                        assert_eq!(selected, if add { covered } else { 2048 - covered });
                        assert!(rect.finish_positions(&current).unwrap().is_none());
                        let mut csv = Vec::new();
                        current.write(&mut csv).unwrap();
                        assert_eq!(Selection::read(&csv[..]).unwrap(), *current);
                        edit.swap(&mut current, &mut count, Some(&world));
                        assert_eq!(*current, base);
                        assert_eq!(count, u64::from(!add));
                    }
                }
            }
        }
    }

    #[test]
    fn empty_positions_guard_huge_fills_and_discard_rejected_brush_segments() {
        let world = one_chunk();
        let mut base = Selection::default();
        base.set(-20, 11, true);
        let mut rect = Rect {
            start: (i32::MIN, i32::MIN),
            end: (i32::MAX, i32::MAX),
            add: true,
            whole: true,
        };
        assert!(matches!(rect.finish_positions(&base), Err(TOO_LARGE)));
        rect.add = false;
        let mut edit = rect.finish_positions(&base).unwrap().unwrap();
        let mut current = Arc::new(base.clone());
        let mut count = 0;
        edit.swap(&mut current, &mut count, Some(&world));
        assert!(current.regions.is_empty());
        edit.swap(&mut current, &mut count, Some(&world));
        assert_eq!(*current, base);
        for to in [(LIMIT as i32 + 1, 0), (i32::MIN, 0)] {
            let mut stroke = Stroke::positions((-2, 0), false, true, &world);
            stroke.extend((0, 0), &world);
            assert!(stroke.preview(Region(0, 0), Mask::default()).contains(0));
            stroke.extend(to, &world);
            stroke.extend((0, 0), &world);
            assert!(stroke.rejected());
            assert!(stroke.preview(Region(0, 0), Mask::default()).is_empty());
            assert!(stroke.finish(&base).is_none());
        }
    }
}
