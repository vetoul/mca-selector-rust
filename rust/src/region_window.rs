//! Visit a rectangle in an index ordered first by X, then by Z.
//! Keep the same key order for selection merges, brush strokes and paste runs.
use super::Region;
use rayon::iter::Either;
use std::collections::BTreeMap;

#[inline]
pub(super) fn regions_in<T>(
    index: &BTreeMap<Region, T>,
    [left, top, right, bottom]: [i32; 4],
) -> impl Iterator<Item = (&Region, &T)> {
    let columns = u64::from(left.abs_diff(right)) + 1;
    let rows = u64::from(top.abs_diff(bottom)) + 1;
    // One big tree range clips only its first and last columns. For a
    // narrow strip it can walk thousands of offscreen rows per column.
    // Prefer a sequential scan when the rectangle could cover half the
    // index. Budget a seek like scanning 48 keys, so a sparse view never
    // probes millions of empty columns between distant outposts.
    const SEEK_COST: u64 = 48;
    if columns <= index.len() as u64 / (2 * rows + SEEK_COST) {
        Either::Left(
            (left..=right).flat_map(move |x| index.range(Region(x, top)..=Region(x, bottom))),
        )
    } else {
        Either::Right(
            index
                .range(Region(left, top)..=Region(right, bottom))
                .filter(move |(r, _)| (top..=bottom).contains(&r.1)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipped_columns_match_a_scalar_walk_in_key_order() {
        let map = (-48..48)
            .flat_map(|x| (-128..128).map(move |z| Region(x, z)))
            .filter(|&Region(x, z)| x % 5 != 0 && (x + z) % 7 != 0)
            .enumerate()
            .map(|(i, r)| (r, i))
            .collect::<BTreeMap<_, _>>();
        for width in [0, 7, 31, 120] {
            for height in [0, 8, 127, 350] {
                for (left, top) in [(-69, -128), (-5, 0), (2, -90), (36, 119), (0, 153)] {
                    let right = left + width;
                    let bottom = top + height;
                    let expected = map.iter().filter(|(r, _)| {
                        (left..=right).contains(&r.0) && (top..=bottom).contains(&r.1)
                    });
                    let bounds = [left, top, right, bottom];
                    assert!(regions_in(&map, bounds).eq(expected), "{bounds:?}");
                }
            }
        }
    }

    #[test]
    fn distant_keys_and_extreme_bounds_only_visit_stored_positions() {
        let map = BTreeMap::from([
            (Region(i32::MIN, -4), 1),
            (Region(-4_000_000, -4), 2),
            (Region(0, 2), 3),
            (Region(4_000_000, -4), 4),
            (Region(i32::MAX, i32::MAX), 5),
        ]);
        let ids = |bounds| {
            regions_in(&map, bounds)
                .map(|(_, &id)| id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids([i32::MIN, -4, i32::MAX, -4]), [1, 2, 4]);
        assert_eq!(
            ids([i32::MIN, i32::MIN, i32::MAX, i32::MAX]),
            [1, 2, 3, 4, 5]
        );
        assert!(ids([-999, 3, 999, 4]).is_empty());
        assert_eq!(ids([i32::MAX, i32::MIN, i32::MAX, i32::MAX]), [5]);
    }
}
