use super::*;
use image::Rgba;

#[path = "marker_pick_tests.rs"]
mod marker_pick;

// Keep the pre-optimization renderer as an independent pixel oracle.
fn reference(
    c: Camera,
    world: &World,
    selection: &Selection,
    stroke: Option<&Stroke>,
    colors: [u32; 2],
) -> (RgbaImage, usize) {
    // At most 4 MiB of BGRA regardless of the world size or display DPI.
    let ratio = (1024. / c.width.max(c.height)).min(1.);
    let width = (c.width * ratio).round().max(1.) as u32;
    let height = (c.height * ratio).round().max(1.) as u32;
    let mut frame = RgbaImage::new(width, height);
    let [left, top, right, bottom] = c.region_bounds();
    let edge = 32. * c.scale;
    let extent = edge.max(marker_size(world));
    let span = |region: i32, center: f64, size: u32, length: f64| {
        let x = (f64::from(region) * 32. + 16. - center) * c.scale;
        let point = (x / length + 0.5) * f64::from(size);
        let half = (extent * f64::from(size) / length * 0.5).max(1.);
        let pixel = |p: f64| (p.round() as u32).min(size);
        pixel(point - half)..pixel(point + half)
    };
    let mut count = 0;
    // Traverse actual region keys only, including for worlds whose outposts
    // are separated by tens of thousands of empty region columns.
    let bounds = Region(left, i32::MIN)..=Region(right, i32::MAX);
    // Both indexes are ordered by region. Advance the selection iterator
    // with the world instead of doing a tree lookup per visible region.
    let mut masks = selection.regions.range(bounds.clone()).peekable();
    for (&r, present) in world.regions.range(bounds) {
        if r.1 < top || r.1 > bottom || present.is_empty() {
            continue;
        }
        count += 1;
        while masks.peek().is_some_and(|(key, _)| **key < r) {
            masks.next();
        }
        let explicit = masks.next_if(|(key, _)| **key == r).map(|(_, mask)| **mask);
        let density = if *present == Mask::FULL {
            1024
        } else {
            present.len()
        };
        let selected = match (stroke, explicit) {
            (Some(stroke), mask) => {
                let base = mask.unwrap_or_default();
                let base = if selection.inverted {
                    base.inverted()
                } else {
                    base
                };
                stroke.preview(r, base).intersect(*present).len()
            }
            (None, mask) => {
                let n = mask.map_or(0, |m| m.intersect(*present).len());
                if selection.inverted { density - n } else { n }
            }
        };
        // When several regions fall into the same pixel, selection wins
        // over terrain, then the denser coverage wins within each class.
        let color = if selected > 0 {
            // At sub-pixel zoom these are occupancy markers, not fills.
            // Their alpha encodes density, independent of fill opacity.
            let [b, g, r, _] = colors[usize::from(selected == density)].to_le_bytes();
            Rgba([b, g, r, 242 + (13 * selected / density) as u8])
        } else if world.regions.len() <= 128 {
            Rgba([252, 184, 108, 240])
        } else {
            Rgba([154, 151, 71, 164 + (28 * density / 1024) as u8])
        };
        let columns = span(r.0, c.x, width, c.width);
        for z in span(r.1, c.z, height, c.height) {
            for x in columns.clone() {
                let pixel = frame.get_pixel_mut(x, z);
                if pixel[3] < color[3] {
                    *pixel = color;
                }
            }
        }
    }
    (frame, count)
}

fn raster(
    c: Camera,
    world: &World,
    selected: &Selection,
    stroke: Option<&Stroke>,
    colors: [u32; 2],
) -> (RgbaImage, usize) {
    let actual = project(c, world, selected, stroke, colors, &mut Runs::default());
    let expected = reference(c, world, selected, stroke, colors);
    assert_eq!(actual.1, expected.1);
    assert!(actual.0 == expected.0);
    actual
}

fn sample() -> World {
    World {
        base: Default::default(),
        root: Default::default(),
        layers: Default::default(),
        revision: Default::default(),
        dimensions: vec![],
        dimension: 0,
        count: 3072,
        regions: [
            (Region(-58000, -30000), Mask::FULL),
            (Region(-57999, -30000), Mask::FULL),
            (Region(58000, 30000), Mask::FULL),
        ]
        .into(),
    }
}

#[test]
#[ignore = "manual timing of CPU coverage, excludes indexing, texture upload and paint"]
fn coverage_cost() {
    use std::{hint::black_box, time::Instant};
    let mut w = sample();
    w.regions = (-128..128)
        .flat_map(|x| (-128..128).map(move |z| (Region(x, z), Mask::FULL)))
        .collect();
    w.count = w.regions.len() as u64 * 1024;
    let w = Arc::new(w);
    let mut c = Camera {
        width: 1008.,
        height: 724.,
        ..Default::default()
    };
    c.fit(&w);
    let mut sel = Selection::default();
    for r in w.regions.keys().step_by(10) {
        sel.set_mask(*r, Mask::FULL);
    }
    let sel = Arc::new(sel);
    let mut cache = CoverageCache::default();
    let mut timings = Vec::new();
    for _ in 0..51 {
        c.x += 1.;
        let start = Instant::now();
        let image = black_box(cache.get(c, &w, &sel, None, Highlights::default()));
        timings.push(start.elapsed().as_secs_f64() * 1000.);
        assert_eq!(image.regions, 65536);
    }
    let start = Instant::now();
    for _ in 0..10000 {
        black_box(cache.get(black_box(c), &w, &sel, None, Highlights::default()));
    }
    let reuse = start.elapsed().as_secs_f64() * 100_000.;
    timings.sort_unstable_by(f64::total_cmp);
    eprintln!(
        "65536 regions: raster median {:.3} ms, p95 {:.3} ms, cached lookup {reuse:.2} ns",
        timings[25], timings[48]
    );
}

#[test]
fn inverted_selection_and_live_brush_respect_missing_regions() {
    let w = Arc::new(sample());
    let mut c = Camera::default();
    c.fit(&w);
    let mut selection = Selection {
        inverted: true,
        ..Default::default()
    };
    for &r in w
        .regions
        .keys()
        .chain([Region(0, 0), Region(-58000, -30001)].iter())
    {
        selection.set_mask(r, Mask::default());
    }
    let highlight = |stroke: Option<&Stroke>| {
        let (image, count) = raster(c, &w, &selection, stroke, [0x123456, 0x654321]);
        assert_eq!(count, 3);
        image.pixels().any(|p| p[3] >= 242)
    };
    assert!(!highlight(None));
    let stroke = Stroke::new((58000 * 32, 30000 * 32), true, true, &w);
    assert!(highlight(Some(&stroke)));
    assert!(!highlight(None));
    let mut selected = Arc::new(selection);
    let mut count = w.count_selected(&selected);
    stroke
        .finish(&selected)
        .unwrap()
        .swap(&mut selected, &mut count, Some(&w));
    assert_eq!(count, w.count_selected(&selected));
    let (image, _) = raster(c, &w, &selected, None, [0x123456, 0x654321]);
    assert!(image.pixels().any(|p| p[3] >= 242));
}

#[test]
fn overlap_preserves_selection_and_interaction() {
    let w = Arc::new(sample());
    let mut camera = Camera {
        width: 8192.,
        height: 4608.,
        ..Default::default()
    };
    camera.fit(&w);
    assert_eq!(camera.percentage(), "0.01%");
    let mut small = Camera::default();
    small.fit(&w);
    assert_eq!(small.percentage(), "<0.01%");
    let mut selected = Selection::default();
    selected.set(-58000 * 32, -30000 * 32, true);
    let (frame, count) = raster(camera, &w, &selected, None, [0x123456, 0x654321]);
    assert_eq!(count, 3);
    assert!(frame.len() <= 4 * 1024 * 1024);
    assert!(frame.pixels().any(|p| p[3] >= 242));
    assert!(frame.pixels().any(|p| (1..242).contains(&p[3])));
    let (x, z) = Region(58000, 30000).chunk(0);
    let p = (
        camera.width * 0.5 + (x as f64 - camera.x) * camera.scale + 2.,
        camera.height * 0.5 + (z as f64 - camera.z) * camera.scale - 2.,
    );
    let mut cache = CoverageCache::default();
    let hit = camera.pick(p, &w, &cache);
    assert_eq!(Region::at(hit.0, hit.1).0, Region(58000, 30000));
    let sel = Arc::new(selected);
    let a = cache.get(camera, &w, &sel, None, Highlights::default());
    assert_eq!(camera.pick(p, &w, &cache), hit);
    let b = cache.get(camera, &w, &sel, None, Highlights::default());
    assert!(Arc::ptr_eq(&a.image, &b.image));
    let next = Highlights {
        chunk: 0x12345680,
        region: 0x12345680,
        ..Default::default()
    };
    let different = cache.get(camera, &w, &sel, None, next);
    assert!(!Arc::ptr_eq(&different.image, &a.image));
    assert!(
        different
            .image
            .as_bytes(0)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|p| p[..3] == [0x56, 0x34, 0x12])
    );
    let c = cache.get(
        camera,
        &w,
        &Arc::new(Selection::default()),
        None,
        Highlights::default(),
    );
    assert!(!Arc::ptr_eq(&a.image, &c.image));
}

fn check_frame(
    cache: &mut CoverageCache,
    c: Camera,
    world: &Arc<World>,
    selection: &Arc<Selection>,
    stroke: Option<&Stroke>,
    highlights: Highlights,
) -> Coverage {
    let actual = cache.get(c, world, selection, stroke, highlights);
    let (expected, count) = reference(
        c,
        world,
        selection,
        stroke,
        [highlights.chunk >> 8, highlights.region >> 8],
    );
    assert_eq!(actual.regions, count);
    let pixels = actual.image.as_bytes(0).unwrap();
    if pixels != expected.as_raw().as_slice() {
        let diff = pixels.iter().zip(expected.iter()).position(|(a, b)| a != b);
        panic!(
            "overview differs at byte {diff:?} for scale {}, center ({}, {})",
            c.scale, c.x, c.z
        );
    }
    actual
}

#[test]
fn overview_matches_individual_markers_through_pan_zoom_and_brush_cancellation() {
    let mut w = sample();
    let mut s = Selection::default();
    // Include empty column gaps, isolated chunks, full regions, and
    // different densities that quantize to the same marker intensity.
    w.regions.clear();
    for x in -26..=26 {
        for z in -28..=28 {
            let r = Region(x, z);
            let bits = (x * 155 + z * 27).unsigned_abs();
            if bits.is_multiple_of(17) {
                continue;
            }
            let present = match bits % 8 {
                0 => Mask::default(),
                1 => {
                    let mut mask = Mask::default();
                    mask.set(527, true);
                    mask
                }
                2..=4 => Mask([u64::MAX >> (bits % 63); 16]),
                _ => Mask::FULL,
            };
            w.regions.insert(r, present);
            if bits % 7 < 4 {
                s.set_mask(r, Mask([u64::MAX << (bits % 64); 16]));
            }
        }
    }
    // A long run with identical densities straddles the top and bottom.
    for z in -60..=60 {
        let r = Region(-2, z);
        w.regions.insert(r, Mask::FULL);
        s.set_mask(r, Mask::default());
    }
    let mut world = Arc::new(w);
    let mut selection = Arc::new(s);
    let mut cache = CoverageCache::default();
    let mut c = Camera {
        width: 513.,
        height: 291.,
        ..Default::default()
    };
    let colors = Highlights::default();
    for inverted in [false, true] {
        Arc::make_mut(&mut selection).inverted = inverted;
        for scale in [
            0.0125,
            0.09,
            0.140625,
            0.15625,
            0.15625000001,
            0.21,
            0.25,
            0.625,
        ] {
            c.scale = scale;
            for x in [0., 12.5, -31.75, 64., 512., -800.] {
                c.x = x;
                c.z = x * 0.5;
                check_frame(&mut cache, c, &world, &selection, None, colors);
            }
        }
        c.x = 0.;
        c.z = 0.;
        c.scale = 0.126;
        for whole in [true, false] {
            for add in [true, false] {
                let before = check_frame(&mut cache, c, &world, &selection, None, colors);
                let mut stroke = Stroke::new((-64, -1856), whole, add, &world);
                for end in [(-64, 1856), (740, 32), (-784, -44)] {
                    stroke.extend(end, &world);
                    check_frame(&mut cache, c, &world, &selection, Some(&stroke), colors);
                }
                let restored = check_frame(&mut cache, c, &world, &selection, None, colors);
                assert!(Arc::ptr_eq(&before.image, &restored.image));
            }
        }
    }
    // Same viewport, different index. The old runs cannot be reused.
    world = Arc::new(sample());
    check_frame(&mut cache, c, &world, &selection, None, colors);
    c.fit(&world);
    check_frame(&mut cache, c, &world, &selection, None, colors);
}

#[test]
fn clipped_markers_and_subpixel_highlights_preserve_the_highest_alpha() {
    let mut w = sample();
    w.regions = (0..=1024)
        .map(|i| {
            let mut mask = Mask::default();
            for bit in 0..i {
                mask.set(bit, true)
            }
            (Region(i as i32 % 41 - 20, i as i32 / 41 - 12), mask)
        })
        .collect();
    let world = Arc::new(w);
    let mut selection = Arc::new(Selection::default());
    let mut cache = CoverageCache::default();
    let mut c = Camera {
        width: 3840.,
        height: 2160.,
        scale: 0.11,
        ..Default::default()
    };
    for n in [0u64, 1, 0x5555_5555_5555_5555, u64::MAX] {
        let s = Arc::make_mut(&mut selection);
        for &r in world.regions.keys() {
            s.set_mask(r, Mask([n; 16]));
        }
        for t in [0., 0.5, 127., 16384.] {
            c.x = t;
            c.z = -t;
            check_frame(
                &mut cache,
                c,
                &world,
                &selection,
                None,
                Highlights::default(),
            );
        }
    }
}

#[test]
fn fragmented_views_stream_at_the_limit_without_losing_regions() {
    let mut w = sample();
    // More markers than fit in the run budget, with no consecutive rows.
    let len = (1 << 17) + 31;
    w.regions = (0..len)
        .map(|i| (Region(i / 512, (i % 512) * 2), Mask::FULL))
        .collect();
    let mut c = Camera {
        width: 640.,
        height: 480.,
        ..Default::default()
    };
    c.fit(&w);
    let world = Arc::new(w);
    let selection = Arc::new(Selection::default());
    let mut cache = CoverageCache::default();
    let mut stroke = Stroke::new((0, 0), true, true, &world);
    stroke.extend((256 * 32, 0), &world);
    for active in [None, Some(&stroke), None] {
        c.x += 1.;
        let frame = check_frame(
            &mut cache,
            c,
            &world,
            &selection,
            active,
            Highlights::default(),
        );
        assert_eq!(frame.regions, len as usize);
        assert!(!cache.runs.covers(c.region_bounds()));
        let p = (c.width * 0.5, c.height * 0.5);
        assert_eq!(
            c.pick(p, &world, &cache),
            c.pick(p, &world, &CoverageCache::default())
        );
    }
}

#[test]
fn long_column_splits_at_the_storage_limit_and_clips_when_zooming_in() {
    let mut w = sample();
    w.regions = (-32770..32770)
        .map(|z| (Region(-1, z), Mask::FULL))
        .collect();
    let mut c = Camera {
        width: 700.,
        height: 503.,
        ..Default::default()
    };
    c.fit(&w);
    let world = Arc::new(w);
    let selection = Arc::new(Selection::default());
    let mut cache = CoverageCache::default();
    for scale in [c.scale, 0.002, 0.18, 0.5] {
        c.scale = scale;
        check_frame(
            &mut cache,
            c,
            &world,
            &selection,
            None,
            Highlights::default(),
        );
    }
}

#[test]
#[ignore = "manual CPU comparison of identical overview frames, no window or GPU"]
fn compare_overview_frames() {
    use std::{hint::black_box, time::Instant};
    let mut w = sample();
    w.regions = (-128..128)
        .flat_map(|x| (-128..128).map(move |z| (Region(x, z), Mask::FULL)))
        .collect();
    w.count = w.regions.len() as u64 * 1024;
    let mut c = Camera {
        width: 1008.,
        height: 724.,
        ..Default::default()
    };
    c.fit(&w);
    let mut s = Selection::default();
    let colors = [0x90fe33, 0x123456];
    for mode in ["dense", "mixed", "brush", "fragmented"] {
        if mode == "mixed" {
            for r in w.regions.keys().step_by(10) {
                s.set_mask(*r, Mask::FULL);
            }
        } else if mode == "fragmented" {
            for (i, mask) in w.regions.values_mut().enumerate() {
                *mask = Mask([u64::MAX >> (i % 63); 16]);
            }
        }
        let mut stroke = Stroke::new((-4096, -4096), true, true, &w);
        let mut runs = Runs::default();
        let mut times = [[0f64; 30]; 3];
        for turn in 0..33 {
            c.x += 1.25;
            stroke.extend((turn as i32 * 32 - 4096, 128), &w);
            let active = (mode == "brush").then_some(&stroke);
            let mut outputs: [Option<(RgbaImage, usize)>; 3] = Default::default();
            for n in 0..3 {
                let method = (n + turn) % 3;
                let start = Instant::now();
                outputs[method] = Some(black_box(match method {
                    0 => reference(c, &w, &s, active, colors),
                    1 => project(c, &w, &s, active, colors, &mut Runs::default()),
                    _ => project(c, &w, &s, active, colors, &mut runs),
                }));
                if turn >= 3 {
                    times[method][turn - 3] = start.elapsed().as_secs_f64() * 1000.;
                }
            }
            assert!(outputs[0] == outputs[1] && outputs[1] == outputs[2]);
        }
        for (name, mut samples) in ["reference", "cold", "reuse"].into_iter().zip(times) {
            samples.sort_unstable_by(f64::total_cmp);
            eprintln!(
                "{mode} {name} {:.4} ms, p95 {:.4} ms",
                (samples[14] + samples[15]) * 0.5,
                samples[28]
            );
        }
    }
}
