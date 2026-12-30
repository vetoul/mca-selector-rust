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

fn patterned(count: i32, stride: i32, inverted: bool) -> Selection {
    let regions = (0..count).map(|i| {
        let key = Region(i * stride - 50, (i * stride % 3) - 1);
        let bits = if i % 7 == 0 {
            Mask::FULL
        } else {
            let word = 0xf103_8476_c92d_be5a_u64.rotate_left(i as u32);
            Mask([word; 16])
        };
        (key, bits.into())
    });
    Selection {
        inverted,
        regions: regions.collect(),
    }
}

#[test]
fn sparse_and_ordered_merges_match_each_mask_and_the_default_outside_both_inputs() {
    for (size, stride) in [(0, 1), (15, 8), (16, 8), (17, 8), (128, 2)] {
        for a in [false, true] {
            for b in [false, true] {
                let large = patterned(128, 1, a);
                let small = patterned(size, stride, b);
                for (base, incoming) in [(&large, &small), (&small, &large)] {
                    for mode in [Combine::Add, Combine::Subtract, Combine::Intersect] {
                        let result = base.combine(incoming.clone(), mode);
                        assert!(result.regions.values().all(|m| !m.is_empty()));
                        let outside = Region(-500, 400);
                        for &key in base
                            .regions
                            .keys()
                            .chain(incoming.regions.keys())
                            .chain(result.regions.keys())
                            .chain([&outside])
                        {
                            let x = base.mask(key);
                            let y = incoming.mask(key);
                            let expected = match mode {
                                Combine::Add => x.union(y),
                                Combine::Subtract => x.intersect(y.inverted()),
                                Combine::Intersect => x.intersect(y),
                                Combine::Replace => unreachable!(),
                            };
                            assert_eq!(
                                result.mask(key),
                                expected,
                                "{key:?} {mode:?} {a} {b} {size}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn cancelled_merges_discard_partial_work_and_preserve_the_original() {
    use std::cell::Cell;

    let mut selection = patterned(1024, 1, false);
    for inverted in [true, false] {
        selection.inverted = inverted;
        let original = selection.clone();
        for (size, stride) in [(1024, 2), (64, 16), (8192, 1)] {
            for mode in [Combine::Add, Combine::Subtract, Combine::Intersect] {
                let checks = Cell::new(0);
                let result = selection.combine_while(patterned(size, stride, false), mode, || {
                    checks.set(checks.get() + 1);
                    checks.get() < 20
                });
                assert!(result.is_err(), "{mode:?} {size} {inverted}");
                assert_eq!(checks.get(), 20);
                assert_eq!(selection, original);
            }
        }
        assert!(
            selection
                .combine_while(Selection::default(), Combine::Replace, || false)
                .is_err()
        );
    }
}

#[test]
#[ignore = "times in-memory selection merges over 134 million chunk positions"]
fn time_large_combinations() {
    use std::time::Instant;

    const N: i32 = 131_072;
    let a = Mask([0xaaaa_aaaa_aaaa_aaaa; 16]);
    let b = Mask([0x3333_3333_3333_3333; 16]);
    let make = |bits: Mask, step: usize, inverted| Selection {
        inverted,
        regions: (0..N)
            .step_by(step)
            .map(|i| (Region(i / 512 - 128, i % 512 - 256), bits.into()))
            .collect(),
    };
    let base = make(a, 1, false);
    for (name, mode, bits, step, inverted, common, other) in [
        ("add", Combine::Add, b, 1, false, 768, 512),
        ("subtract", Combine::Subtract, b, 1, false, 256, 512),
        ("intersect", Combine::Intersect, b, 1, false, 256, 0),
        ("clear", Combine::Subtract, Mask::FULL, 1, false, 0, 512),
        ("remove-sparse", Combine::Subtract, b, 256, false, 256, 512),
        ("add-inverted", Combine::Add, b, 256, true, 768, 1024),
    ] {
        let input = make(bits, step, inverted);
        let start = Instant::now();
        let result = base.combine(input, mode);
        let elapsed = start.elapsed();
        assert_eq!(result.inverted, inverted);
        assert!(result.regions.values().all(|mask| !mask.is_empty()));
        for i in 0..N {
            let key = Region(i / 512 - 128, i % 512 - 256);
            let expected = if (i as usize).is_multiple_of(step) {
                common
            } else {
                other
            };
            assert_eq!(result.mask(key).len(), expected, "{name} {i}");
        }
        println!("{name} {} us", elapsed.as_micros());
    }
}
