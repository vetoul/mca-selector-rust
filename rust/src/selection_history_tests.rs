use super::*;
use crate::viewport::Rect;
use std::time::Instant;

#[test]
fn whole_runs_leave_untouched_csv_slots_inside_and_between_columns() {
    let mut world = tests::world(14);
    world.regions.retain(|&Region(x, z), _| (x + z) % 5 != 0);
    world.count = world.regions.len() as u64 * 1024;
    let world = Arc::new(world);
    for inverted in [false, true] {
        let mut base = Selection {
            inverted,
            ..Default::default()
        };
        for x in -16..16 {
            for z in -16..16 {
                let r = Region(x, z);
                if !world.regions.contains_key(&r) {
                    base.regions.insert(r, Mask([0x8800; 16]).into());
                } else if x == 0 {
                    base.regions.insert(r, Mask::FULL.into());
                }
            }
        }
        let rect = Rect {
            start: (-384, -384),
            end: (383, 383),
            whole: true,
            add: !inverted,
        };
        let mut selected = Arc::new(base.clone());
        let mut expected = base.clone();
        rect.scalar(&mut expected, &world);
        let mut count = world.count_selected(&base);
        let mut edit = rect.finish(&base, &world).unwrap();
        for state in [&expected, &base, &expected, &base] {
            edit.swap(&mut selected, &mut count, Some(&world));
            assert_eq!(*selected, *state);
            assert_eq!(count, world.count_selected(state));
        }
    }
}

#[test]
fn undo_recounts_when_an_equally_large_world_moves_its_chunks() {
    let make_world = |left: bool| {
        let mut w = tests::world(16);
        for (&Region(x, _), mask) in &mut w.regions {
            if (x < 0) == left {
                *mask = Mask([1; 16]);
            }
        }
        w.count = w.regions.values().map(|m| u64::from(m.len())).sum();
        Arc::new(w)
    };
    let world = make_world(false);
    let weak = Arc::downgrade(&world);
    let mut selected = Arc::new(Selection {
        inverted: false,
        regions: world
            .regions
            .keys()
            .filter(|r| r.0 < 0)
            .map(|&r| (r, Mask::FULL.into()))
            .collect(),
    });
    let initial = selected.clone();
    let mut count = world.count_selected(&selected);
    let mut edit = Rect {
        start: (0, -512),
        end: (511, 511),
        whole: true,
        add: true,
    }
    .finish(&selected, &world)
    .unwrap();
    edit.swap(&mut selected, &mut count, Some(&world));
    assert_eq!(count, world.count);
    let moved = make_world(true);
    assert_eq!(moved.count, world.count);
    drop(world);
    assert!(weak.upgrade().is_none());
    for _ in 0..3 {
        edit.swap(&mut selected, &mut count, Some(&moved));
        assert_eq!(selected, initial);
        assert_eq!(count, 512 * 16);
        edit.swap(&mut selected, &mut count, Some(&moved));
        assert_eq!(count, moved.count);
    }
}

#[test]
fn replacing_the_index_between_drag_and_commit_invalidates_the_live_delta() {
    let full = Arc::new(tests::world(16));
    let mut sparse = tests::world(16);
    for mask in sparse.regions.values_mut() {
        *mask = Mask([1; 16]);
    }
    sparse.count = sparse.regions.len() as u64 * 16;
    let sparse = Arc::new(sparse);
    for whole in [true, false] {
        for inverted in [true, false] {
            let mut selected = Arc::new(Selection {
                inverted,
                ..Default::default()
            });
            let original = selected.clone();
            let rect = Rect {
                start: (-512, -512),
                end: (511, 511),
                whole,
                add: !inverted,
            };
            let mut edit = rect.finish(&selected, &full).unwrap();
            let mut count = sparse.count_selected(&selected);
            edit.swap(&mut selected, &mut count, Some(&sparse));
            assert_eq!(count, if inverted { 0 } else { sparse.count });
            assert_eq!(count, sparse.count_selected(&selected));
            edit.swap(&mut selected, &mut count, Some(&sparse));
            assert_eq!(selected, original);
            assert_eq!(count, sparse.count_selected(&original));
        }
    }
}

#[test]
fn switching_between_bulk_and_incremental_undo_keeps_the_live_count() {
    let world = Arc::new(tests::world(16));
    let mut selected = Arc::new(Selection {
        inverted: false,
        regions: world
            .regions
            .keys()
            .filter(|r| r.0 < 8)
            .map(|&r| (r, Mask::FULL.into()))
            .collect(),
    });
    let mut count = world.count_selected(&selected);
    let mut edit = Rect {
        start: (256, -512),
        end: (511, 511),
        whole: true,
        add: true,
    }
    .finish(&selected, &world)
    .unwrap();
    // The 256 changed keys are a third of the original selection but
    // only a quarter of the result. Each direction uses a different path.
    for _ in 0..3 {
        edit.swap(&mut selected, &mut count, Some(&world));
        assert_eq!(count, world.count);
        edit.swap(&mut selected, &mut count, Some(&world));
        assert_eq!(count, world.count * 3 / 4);
    }
}

#[test]
fn broad_edits_restore_csv_exceptions_and_recount_after_reload() {
    let mut world = tests::world(18);
    world.regions.retain(|&Region(x, z), m| {
        if z % 3 == 0 {
            *m = Mask([0xff00_ff00; 16]);
        }
        (x + z) % 11 != 0
    });
    world.count = world.regions.values().map(|m| u64::from(m.len())).sum();
    let mut reloaded = tests::world(17);
    reloaded.regions.retain(|&Region(x, z), m| {
        *m = Mask([0x5555_5555; 16]);
        (x - z) % 4 != 0
    });
    reloaded.count = reloaded.regions.values().map(|m| u64::from(m.len())).sum();
    let world = Arc::new(world);
    let reloaded = Arc::new(reloaded);
    for inverted in [false, true] {
        let mut original = Selection {
            inverted,
            ..Default::default()
        };
        // Include absent regions in the middle and on either side of the drag.
        for x in -20..20 {
            for z in -20..20 {
                let m = match (x + z) % 3 {
                    0 => continue,
                    1 => Mask::FULL,
                    _ => Mask([0xaaaa_aaaa; 16]),
                };
                original.regions.insert(Region(x, z), m.into());
            }
        }
        for (add, whole) in [(false, true), (true, true), (true, false), (false, false)] {
            let rect = Rect {
                start: (493, 490),
                end: (-497, -499),
                whole,
                add,
            };
            let mut expected = original.clone();
            rect.scalar(&mut expected, &world);
            let mut current = Arc::new(original.clone());
            let snapshot = Arc::clone(&current);
            let mut count = world.count_selected(&current);
            let mut edit = rect.finish(&original, &world).unwrap();
            assert!(matches!(&edit, SelectionEdit::Toggle(c) if c.len() >= 256));
            edit.swap(&mut current, &mut count, Some(&world));
            assert_eq!(*current, expected);
            assert_eq!(count, world.count_selected(&expected));
            assert!(rect.finish(&current, &world).is_none());
            assert_eq!(*snapshot, original);
            let cache = Arc::downgrade(&current);
            count = reloaded.count_selected(&current);
            edit.swap(&mut current, &mut count, Some(&reloaded));
            assert!(cache.upgrade().is_none());
            assert_eq!(*current, original);
            assert_eq!(count, reloaded.count_selected(&original));
            edit.swap(&mut current, &mut count, None);
            assert_eq!(*current, expected);
            assert_eq!(count, 0);
        }
    }
}

#[test]
#[ignore = "manual timing of horizontal drags and undo, no window or file I/O"]
fn time_horizontal_drags() {
    for (width, depth) in [(256, 256), (32, 2048), (2048, 32), (64, 64)] {
        let mut world = tests::world(0);
        world.regions = (-width / 2..width / 2)
            .flat_map(|x| (-depth / 2..depth / 2).map(move |z| (Region(x, z), Mask::FULL)))
            .collect();
        world.count = world.regions.len() as u64 * 1024;
        let world = Arc::new(world);
        let mut selected = Arc::new(Selection::default());
        let mut count = 0;
        for whole in [true, false] {
            let mut elapsed = std::time::Duration::ZERO;
            for row in -64..64 {
                let rect = Rect {
                    start: (width * 16 - 1, row),
                    end: (-width * 16, row),
                    whole,
                    add: true,
                };
                let start = Instant::now();
                let mut edit = rect.finish(&selected, &world).unwrap();
                edit.swap(&mut selected, &mut count, Some(&world));
                elapsed += start.elapsed();

                let bits = if whole { 1024 } else { 32 };
                assert_eq!(count, width as u64 * bits);
                assert_eq!(selected.regions.len(), width as usize);
                let mut expected = Mask::default();
                for i in 0..1024 {
                    expected.set(i, whole || i / 32 == (row & 31) as usize);
                }
                for x in -width / 2..width / 2 {
                    assert_eq!(selected.mask(Region(x, row >> 5)), expected);
                }
                let start = Instant::now();
                edit.swap(&mut selected, &mut count, Some(&world));
                elapsed += start.elapsed();
                assert!(selected.regions.is_empty());
                assert_eq!(count, 0);
            }
            let micros = elapsed.as_micros();
            eprintln!("horizontal {width}x{depth} whole={whole} drag_undo_us={micros}");
        }
    }
}

#[test]
#[ignore = "manual timing of a full pointer undo stack on a large region index"]
fn time_selection_history() {
    time_history(Terrain::Full);
}

#[test]
#[ignore = "manual timing of chunk drags on partially generated regions"]
fn time_occupied_selection_history() {
    time_history(Terrain::Repeated);
}

#[test]
#[ignore = "manual timing of chunk drags with distinct occupancy masks"]
fn time_irregular_selection_history() {
    time_history(Terrain::Irregular);
}

#[test]
#[ignore = "manual timing of whole-region drags across gaps in generated terrain"]
fn time_sparse_region_history() {
    time_history(Terrain::SparseRegions);
}

enum Terrain {
    Full,
    SparseRegions,
    Repeated,
    Irregular,
}

fn time_history(terrain: Terrain) {
    let whole = matches!(terrain, Terrain::Full | Terrain::SparseRegions);
    let mut world = tests::world(128);
    // Start with all CSV positions selected, including empty slots. Chunk
    // strokes must retain the empty slots in four out of five regions.
    let mut selected = Arc::new(Selection {
        inverted: false,
        regions: world.regions.iter().map(|(&r, &m)| (r, m.into())).collect(),
    });
    if !matches!(terrain, Terrain::Full) {
        for (&Region(x, z), present) in &mut world.regions {
            if (x + z) % 5 != 0 {
                *present = if matches!(terrain, Terrain::Irregular) {
                    let mut state = 1 + ((x + 128) * 256 + z + 128) as u64;
                    Mask(std::array::from_fn(|_| {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        state
                    }))
                } else {
                    let word = 0x8888_5555_3333_ffffu64.rotate_left((x * 13 + z) as u32);
                    Mask([word; 16])
                };
            }
        }
        world.count = world.regions.values().map(|m| u64::from(m.len())).sum();
    }
    let world = Arc::new(world);
    let mut count = world.count;
    let edge = |pair: usize| 32 + 4 * pair as i32;
    let verify = |step: usize, selected: &Selection, count: u64| {
        let cutoff = if step.is_multiple_of(2) {
            -128
        } else {
            edge(step / 2)
        };
        assert!(!selected.inverted);
        let mut live = 0;
        let mut actual = selected.regions.iter().map(|(r, m)| (r, &**m));
        for (r, present) in &world.regions {
            let expected = if r.0 < cutoff {
                if whole {
                    Mask::default()
                } else {
                    present.inverted()
                }
            } else {
                live += u64::from(present.len());
                Mask::FULL
            };
            if !expected.is_empty() {
                assert_eq!(actual.next(), Some((r, &expected)));
            }
        }
        assert!(actual.next().is_none());
        assert_eq!(count, live);
    };

    let mut edits = Vec::with_capacity(20);
    let mut elapsed = [std::time::Duration::ZERO; 3];
    for step in 0..20 {
        let rect = Rect {
            start: (-4096, -4096),
            end: (edge(step / 2) * 32 - 1, 4095),
            whole,
            add: step % 2 == 1,
        };
        let started = Instant::now();
        let mut edit = rect.finish(&selected, &world).unwrap();
        edit.swap(&mut selected, &mut count, Some(&world));
        edits.push(edit);
        elapsed[0] += started.elapsed();
        verify(step + 1, &selected, count);
    }
    for (step, edit) in edits.iter_mut().enumerate().rev() {
        let started = Instant::now();
        edit.swap(&mut selected, &mut count, Some(&world));
        elapsed[1] += started.elapsed();
        verify(step, &selected, count);
    }
    for (step, edit) in edits.iter_mut().enumerate() {
        let started = Instant::now();
        edit.swap(&mut selected, &mut count, Some(&world));
        elapsed[2] += started.elapsed();
        verify(step + 1, &selected, count);
    }
    let [apply, undo, redo] = elapsed.map(|d| d.as_secs_f64() * 1000.);
    eprintln!("history apply_ms={apply:.3} undo_ms={undo:.3} redo_ms={redo:.3}");
}
