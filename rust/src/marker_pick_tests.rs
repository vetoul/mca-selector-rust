use super::{Camera, Mask, Region, World, marker_size, sample};

// Keep the previous lookup to compare the exact chunk, including tie order
// when multiple subpixel markers share the pointer.
fn reference(camera: &Camera, p: (f64, f64), world: &World) -> (i32, i32) {
    let cell = camera.chunk_at(p);
    if camera.scale >= crate::viewport::TERRAIN_SCALE {
        return cell;
    }
    let (r, i) = Region::at(cell.0, cell.1);
    if world.regions.get(&r).is_some_and(|mask| mask.contains(i)) {
        return cell;
    }
    let reach = (marker_size(world) * 0.5 + 1.).max(camera.width.max(camera.height) / 1024. + 1.);
    let lo = camera.chunk_at((p.0 - reach, p.1 - reach));
    let hi = camera.chunk_at((p.0 + reach, p.1 + reach));
    let (x, z) = camera.at(p);
    let mut hit = None;
    let mut distance = f64::INFINITY;
    for (&r, mask) in world
        .regions
        .range(Region(lo.0 >> 5, i32::MIN)..=Region(hi.0 >> 5, i32::MAX))
    {
        if r.1 < lo.1 >> 5 || r.1 > hi.1 >> 5 {
            continue;
        }
        let dx = f64::from(r.0) * 32. + 16. - x;
        let dz = f64::from(r.1) * 32. + 16. - z;
        let d = dx * dx + dz * dz;
        if d < distance
            && let Some(first) = mask.indices().next()
        {
            distance = d;
            hit = Some(r.chunk(first));
        }
    }
    hit.unwrap_or(cell)
}

fn sparse_world(width: i32, height: i32, spacing: i32) -> World {
    let mut world = sample();
    world.regions = (0..width)
        .flat_map(|x| {
            (0..height).map(move |z| {
                let region = Region((x - width / 2) * spacing, z - height / 2);
                let mut mask = Mask::default();
                mask.set(((x * 17 + z * 23) % 1024) as usize, true);
                (region, mask)
            })
        })
        .collect();
    world.count = world.regions.len() as u64;
    world
}

#[test]
fn marker_choices_match_the_full_column_scan() {
    for world in [
        sample(),
        sparse_world(8, 16, 1),
        sparse_world(19, 67, 1),
        sparse_world(31, 17, 100_000),
    ] {
        for width in [900., 8192.] {
            for scale in [0.25, 0.249, 0.04, 0.03125, 0.027, 0.01, 0.00001] {
                let mut camera = Camera {
                    scale,
                    width,
                    ..Default::default()
                };
                for i in -64..=64 {
                    camera.x = f64::from(i * 7);
                    camera.z = f64::from(i * 13);
                    let p = (width * 0.5 + f64::from(i % 5), camera.height * 0.5);
                    assert_eq!(
                        camera.pick(p, &world),
                        reference(&camera, p, &world),
                        "width={width}, scale={scale}, i={i}, regions={}",
                        world.regions.len()
                    );
                }
            }
        }
    }
}

#[test]
fn exact_hits_beat_markers_and_ties_use_region_order() {
    let mut world = sparse_world(2, 2, 1);
    let camera = Camera {
        scale: 0.1,
        ..Default::default()
    };
    let p = (camera.width * 0.5, camera.height * 0.5);
    // All four centers are equidistant from the pointer at the origin.
    assert_eq!(camera.pick(p, &world), (-32, -32));
    world.regions.get_mut(&Region(0, 0)).unwrap().set(0, true);
    assert_eq!(camera.pick(p, &world), (0, 0));
}

#[test]
#[ignore = "manual CPU timing of map pointer lookup, no window or GPU"]
fn compare_marker_picking() {
    use std::{hint::black_box, time::Instant};
    for (name, width, height, spacing, scale, z) in [
        ("column", 1, 65536, 1, 0.1, 16.),
        ("square", 256, 256, 1, 0.1, 16.),
        ("overview", 256, 256, 1, 0.001, 16.),
        ("row", 65536, 1, 1, 0.00001, 16.),
        ("row miss", 65536, 1, 1, 0.00001, 1_000_000.),
        ("outposts", 65536, 1, 100, 0.0001, 16.),
    ] {
        let world = sparse_world(width, height, spacing);
        let points: Vec<_> = (0..512)
            .map(|i| {
                let c = Camera {
                    x: 16. + f64::from(i % 11),
                    z: z + f64::from(i % 13),
                    scale,
                    ..Default::default()
                };
                let p = (
                    c.width * 0.5 + f64::from(i * 11 % 7 - 3),
                    c.height * 0.5 + f64::from(i * 31 % 7 - 3),
                );
                (c, p)
            })
            .collect();
        let run = |old| {
            let start = Instant::now();
            let result: Vec<_> = points
                .iter()
                .map(|(c, p)| {
                    if old {
                        reference(c, *p, black_box(&world))
                    } else {
                        c.pick(*p, black_box(&world))
                    }
                })
                .collect();
            (
                result,
                start.elapsed().as_secs_f64() * 1e6 / points.len() as f64,
            )
        };
        let expected = run(true).0;
        assert_eq!(run(false).0, expected);
        for round in 1..=6 {
            let mut times = [0.; 2];
            for old in [round % 2 == 0, round % 2 != 0] {
                let (actual, elapsed) = run(old);
                assert_eq!(actual, expected);
                times[usize::from(old)] = elapsed;
            }
            println!("pick,{name},{round},{:.5},{:.5}", times[1], times[0]);
        }
    }
}
