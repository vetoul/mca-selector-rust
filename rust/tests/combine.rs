use mca_selector::selection::{Combine, Mask, Region, Selection};

#[test]
fn all_inversions_retain_exact_membership_inside_and_outside_the_loaded_world() {
    for a in [false, true] {
        for b in [false, true] {
            let mut left = Selection {
                inverted: a,
                ..Default::default()
            };
            let mut right = Selection {
                inverted: b,
                ..Default::default()
            };
            for x in -99..115 {
                for z in -2..3 {
                    left.set(x, z, (x + z) % 7 == 0);
                    right.set(x, z, (x - z) % 5 == 0);
                }
            }
            left.set_mask(Region(-18, 17), Mask::FULL);
            right.set_mask(Region(-18, 17), Mask::default());
            right.set_mask(Region(33, 45), Mask::FULL);
            for mode in [
                Combine::Replace,
                Combine::Add,
                Combine::Subtract,
                Combine::Intersect,
            ] {
                let out = left.combine(right.clone(), mode);
                let mut csv = vec![];
                out.write(&mut csv).unwrap();
                assert_eq!(out, Selection::read(&csv[..]).unwrap());
                assert!(out.regions.values().all(|m| !m.is_empty()));
                for r in left.regions.keys().chain(right.regions.keys()).chain([
                    &Region(100, -500),
                    &Region(-18, 17),
                    &Region(33, 45),
                ]) {
                    for slot in 0..1024 {
                        let (x, z) = r.chunk(slot);
                        let (m, n) = (left.contains(x, z), right.contains(x, z));
                        let wanted = match mode {
                            Combine::Replace => n,
                            Combine::Add => m || n,
                            Combine::Subtract => m && !n,
                            Combine::Intersect => m && n,
                        };
                        assert_eq!(out.contains(x, z), wanted, "{x} {z} {a} {b} {mode:?}");
                    }
                }
            }
        }
    }
}
