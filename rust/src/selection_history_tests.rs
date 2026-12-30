use super::*;
use crate::viewport::Rect;
use std::time::Instant;

#[test]
fn whole_runs_leave_untouched_csv_slots_inside_and_between_columns() {
    let mut world = tests::world(14);
    world.regions.retain(|&Region(x, z), _| (x + z) % 5 != 0);
    world.count = world.regions.len() as u64 * 1024;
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
    time_history(true);
}

#[test]
#[ignore = "manual timing of chunk drags on partially generated regions"]
fn time_occupied_selection_history() {
    time_history(false);
}

fn time_history(whole: bool) {
    let mut world = tests::world(128);
    // Start with all CSV positions selected, including empty slots. Chunk
    // strokes must retain the empty slots in four out of five regions.
    let mut selected = Arc::new(Selection {
        inverted: false,
        regions: world.regions.iter().map(|(&r, &m)| (r, m.into())).collect(),
    });
    if !whole {
        for (&Region(x, z), present) in &mut world.regions {
            if (x + z) % 5 != 0 {
                let word = 0x8888_5555_3333_ffffu64.rotate_left((x * 13 + z) as u32);
                *present = Mask([word; 16]);
            }
        }
        world.count = world.regions.values().map(|m| u64::from(m.len())).sum();
    }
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
                present.inverted()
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
