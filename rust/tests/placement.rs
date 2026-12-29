use mca_selector::{
    relocate::{ImportCounts, Transfer},
    selection::{Mask, Region, Selection},
    world::World,
};
use std::time::Instant;

fn square(side: i32, mask: Mask) -> World {
    let mut world = World {
        base: Default::default(),
        root: Default::default(),
        layers: Default::default(),
        revision: Default::default(),
        dimensions: Vec::new(),
        dimension: 0,
        regions: Default::default(),
        count: 0,
    };
    for x in -side..side {
        for z in -side..side {
            world.regions.insert(Region(x, z), mask);
            world.count += u64::from(mask.len());
        }
    }
    world
}

fn all() -> Selection {
    Selection {
        inverted: true,
        ..Default::default()
    }
}

// Slot-by-slot reference for moves crossing negative and positive region edges.
fn reference(
    dst: &World,
    source: &World,
    sel: &Selection,
    (dx, dz): (i32, i32),
    overwrite: bool,
) -> Selection {
    let mut targets = Selection::default();
    for (&r, &present) in &source.regions {
        for slot in present.intersect(sel.mask(r)).indices() {
            let (x, z) = r.chunk(slot);
            let (x, z) = (x + dx, z + dz);
            let (to, idx) = Region::at(x, z);
            if overwrite || !dst.regions.get(&to).is_some_and(|m| m.contains(idx)) {
                targets.set(x, z, true);
            }
        }
    }
    targets
}

#[test]
fn all_in_region_offsets_round_trip() {
    let origin = Region(-2, 3);
    let mask = Mask(std::array::from_fn(|n| {
        0xf081_4a2b_df61_9001u64.rotate_left(n as u32)
    }));
    for dx in -31..=0 {
        for dz in 0..32 {
            let mut back = Mask::default();
            mask.translated(origin, (dx, dz), |to, part| {
                assert!(!part.is_empty());
                for slot in part.indices() {
                    let (x, z) = to.chunk(slot);
                    let (from, i) = Region::at(x - dx, z - dz);
                    assert_eq!(from, origin);
                    assert!(mask.contains(i));
                }
                part.translated(to, (-dx, -dz), |from, restored| {
                    assert_eq!(from, origin);
                    assert!(back.intersect(restored).is_empty());
                    back = back.union(restored);
                });
            });
            assert_eq!(back, mask);
        }
    }
}

#[test]
fn translated_selections_match_individual_slots() {
    let src = square(
        2,
        Mask(std::array::from_fn(|n| {
            0x8012_4567_abcd_ef01u64.rotate_left(n as u32)
        })),
    );
    let dst = square(1, Mask([0xaaaa_5555_8888_1111; 16]));
    let mut selected = Selection::default();
    selected.set_mask(Region(-1, 0), Mask::FULL);
    selected.set_mask(Region(0, -1), Mask([0x3000_0001_8000_0007; 16]));
    selected.set(0, 0, true);
    for inverted in [false, true] {
        selected.inverted = inverted;
        for overwrite in [false, true] {
            for delta in [
                (0, 0),
                (32, -32),
                (-1, 1),
                (-33, -64),
                (1, -31),
                (-7, -29),
                (0, 9),
                (31, 0),
            ] {
                let plan = Transfer::import(&dst, &src, &selected, delta, overwrite).unwrap();
                assert_eq!(
                    plan.targets,
                    reference(&dst, &src, &selected, delta, overwrite)
                );
            }
        }
    }
}

#[test]
fn preview_matches_clipped_imports_across_region_edges() {
    let src = square(3, Mask::FULL);
    let dst = square(2, Mask([0xffff_0000_ffff_0000; 16]));
    let mut selected = all();
    selected.set_mask(Region(-2, 0), Mask([33; 16]));
    let mut clip = Selection::default();
    clip.set_mask(Region(1, 0), Mask([0x8888_7777_4444_2222; 16]));
    clip.set_mask(Region(2, 1), Mask::FULL);
    for inverted in [false, true] {
        clip.inverted = inverted;
        for limit in [None, Some(&clip)] {
            for delta in [(0, 0), (3, -18), (-51, 32), (400, -987)] {
                let counts = ImportCounts::preview(&dst, &src, &selected, delta, limit).unwrap();
                for overwrite in [false, true] {
                    let mut expected = reference(&dst, &src, &selected, delta, overwrite);
                    if let Some(scope) = limit {
                        expected.clip(scope);
                    }
                    let expected_count: u64 = expected
                        .regions
                        .values()
                        .map(|mask| u64::from(mask.len()))
                        .sum();
                    assert_eq!(counts.affected(overwrite), expected_count);
                    if overwrite {
                        assert_eq!(counts.occupied, dst.count_selected(&expected));
                    }
                }
            }
        }
    }
    assert!(ImportCounts::preview(&dst, &src, &selected, (i32::MAX, 0), None).is_err());
}

#[test]
fn translated_edges_validate_selected_chunks_only() {
    let src = square(1, Mask::FULL);
    let dst = square(0, Mask::FULL);
    for axis in [(0, 1), (1, 0), (1, 1)] {
        for n in [-1_875_000, 1_874_999] {
            let delta = (axis.0 * n, axis.1 * n);
            let mut sel = Selection::default();
            sel.set(0, 0, true);
            let plan = Transfer::import(&dst, &src, &sel, delta, false).unwrap();
            assert!(plan.targets.contains(delta.0, delta.1));
            let preview = ImportCounts::preview(&dst, &src, &sel, delta, None).unwrap();
            assert_eq!(preview.empty, 1);
            sel.set(delta.0.signum(), delta.1.signum(), true);
            assert!(Transfer::import(&dst, &src, &sel, delta, false).is_err());
            assert!(ImportCounts::preview(&dst, &src, &sel, delta, None).is_err());
        }
    }
    for delta in [(i32::MAX, 0), (i32::MIN, 0), (0, i32::MAX), (0, i32::MIN)] {
        assert!(Transfer::import(&dst, &src, &all(), delta, true).is_err());
    }
}

#[test]
fn zero_offset_keeps_stored_chunks_beyond_the_placement_limits() {
    let mut src = square(0, Mask::FULL);
    let dst = square(0, Mask::FULL);
    let mut selected = Selection::default();
    selected.set(1_875_000, -1_875_001, true);
    src.regions = selected.regions.iter().map(|(&r, m)| (r, **m)).collect();
    src.count = 1;
    let plan = Transfer::import(&dst, &src, &selected, (0, 0), false).unwrap();
    assert_eq!(plan.targets, selected);
    let preview = ImportCounts::preview(&dst, &src, &selected, (0, 0), None).unwrap();
    assert_eq!(preview.empty, 1);
}

#[test]
#[ignore = "measures target planning in memory, without reading or writing a save"]
fn benchmark_import_placement() {
    let dst = square(32, Mask([0x5555_aaaa_5555_aaaa; 16]));
    for (mask, delta, overwrite) in [
        (Mask::FULL, (13, -17), false),
        (Mask::FULL, (-32, 64), true),
        (Mask([1; 16]), (13, -17), false),
    ] {
        let src = square(32, mask);
        let sel = all();
        let expected = reference(&dst, &src, &sel, delta, overwrite);
        let mut times = Vec::new();
        for run in 0..8 {
            let start = Instant::now();
            let plan = Transfer::import(&dst, &src, &sel, delta, overwrite).unwrap();
            let elapsed = start.elapsed();
            assert_eq!(plan.targets, expected);
            if run > 0 {
                times.push(elapsed);
            }
        }
        times.sort_unstable();
        let count: u64 = expected.regions.values().map(|m| u64::from(m.len())).sum();
        println!(
            "{} chunks, {delta:?}, overwrite={overwrite}, {count} targets, median {:?}",
            src.count, times[3]
        );
    }
}
