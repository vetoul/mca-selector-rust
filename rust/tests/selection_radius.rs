use anyhow::Result;
use mca_selector::selection::{Mask, Region, Selection};

#[test]
fn rounded_strips_keep_gaps_and_corners_across_region_boundaries() -> Result<()> {
    // The longest strip wraps the row buffer even at radius 128. Include
    // a one-line gap, an entire missing region row and a change in width.
    let strips: [(i32, i32, i32, i32); 7] = [
        (-100, -201, -66, 96),
        (12, -201, 39, 96),
        (44, -201, 45, 96),
        (-100, 98, -66, 113),
        (12, 98, 39, 113),
        (44, 98, 45, 113),
        (-98, 192, -63, 259),
    ];
    let mut source = Selection::default();
    for (left, top, right, bottom) in strips {
        for z in top..=bottom {
            for x in left..=right {
                source.set(x, z, true);
            }
        }
    }
    for radius in [2i32, 3, 7, 31, 32, 43, 44, 64, 127, 128] {
        // Independent of the sweep, use the distance to the closest point
        // in each rectangle. Include the empty space on all four sides.
        let mut expected = Selection::default();
        for z in -201 - radius..=259 + radius {
            for x in -100 - radius..=45 + radius {
                if strips.iter().any(|&(left, top, right, bottom)| {
                    let dx = x - x.clamp(left, right);
                    let dz = z - z.clamp(top, bottom);
                    (dx * dx + dz * dz) * 100 <= (10 * radius + 3).pow(2)
                }) {
                    expected.set(x, z, true);
                }
            }
        }
        assert_eq!(source.expand(radius)?, expected, "radius {radius}");
    }
    Ok(())
}

#[test]
fn staggered_strips_do_not_hide_new_intervals() -> Result<()> {
    // Equal numbers of intervals do not imply containment. Alternate
    // a wider middle span with a narrower one and keep both ends fixed.
    let mut source = Selection::default();
    for z in -50..=50 {
        for x in [-64, 0, 64] {
            source.set(x, z, true);
        }
        if z % 2 == 0 {
            source.set(1, z, true);
        }
    }
    for radius in 2i32..=20 {
        let mut expected = Selection::default();
        for (&region, mask) in &source.regions {
            for i in mask.indices() {
                let (x, z) = region.chunk(i);
                for dz in -radius..=radius {
                    for dx in -radius..=radius {
                        if 100 * (dx * dx + dz * dz) <= (10 * radius + 3).pow(2) {
                            expected.set(x + dx, z + dz, true);
                        }
                    }
                }
            }
        }
        assert_eq!(source.expand(radius)?, expected);
    }
    Ok(())
}

#[test]
#[ignore = "times radius expansion on a 16.8-million-chunk grid"]
fn large_radius_strips() -> Result<()> {
    use std::time::Instant;

    let mut scope = Selection::default();
    let mut source = Selection::default();
    for x in -64..64 {
        for z in -64..64 {
            scope.set_mask(Region(x, z), Mask::FULL);
            if x % 12 == 0 {
                source.set_mask(Region(x, z), Mask::FULL);
            }
        }
    }
    for radius in [32, 128] {
        let start = Instant::now();
        let grown = source.expand_into_while(radius, Some(&scope.regions), || true)?;
        let elapsed = start.elapsed();
        // Each strip fills the full height of the scope. Multiples of 32
        // leave no partial regions after clipping.
        let mut expected = Selection::default();
        for &Region(x, z) in scope.regions.keys() {
            if (-5..=5).any(|i| (x - i * 12).abs() <= radius / 32) {
                expected.set_mask(Region(x, z), Mask::FULL);
            }
        }
        assert_eq!(grown, expected);
        println!(
            "radius={radius} regions={} us={}",
            grown.regions.len(),
            elapsed.as_micros()
        );
    }
    Ok(())
}
