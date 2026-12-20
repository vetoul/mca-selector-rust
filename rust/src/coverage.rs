//! Draw a screen-sized overview when a whole region fits under eight
//! pixels or the viewport would require too many individual textures.
use super::{Camera, Region, RenderImage, Selection, Stroke, World};
use image::{Rgba, RgbaImage};
use std::sync::{Arc, Weak};

#[derive(Clone)]
pub struct Coverage {
    pub image: Arc<RenderImage>,
    pub regions: usize,
}

struct Entry {
    camera: Camera,
    world: Weak<World>,
    selected: Weak<Selection>,
    frame: Coverage,
}

#[derive(Default)]
pub struct CoverageCache(Option<Entry>);

impl CoverageCache {
    pub fn get(
        &mut self,
        camera: Camera,
        world: &Arc<World>,
        selected: &Arc<Selection>,
        stroke: Option<&Stroke>,
    ) -> Coverage {
        // Pointer motion without a camera or selection change needs no
        // new map walk. A live stroke is transient and never cached.
        if stroke.is_none()
            && let Some(old) = &self.0
            && old.camera == camera
            && old.world.as_ptr() == Arc::as_ptr(world)
            && old.selected.as_ptr() == Arc::as_ptr(selected)
        {
            return old.frame.clone();
        }
        let (pixels, regions) = raster(camera, world, selected, stroke);
        let frame = Coverage {
            image: Arc::new(RenderImage::new([image::Frame::new(pixels)])),
            regions,
        };
        if stroke.is_none() {
            self.0 = Some(Entry {
                camera,
                world: Arc::downgrade(world),
                selected: Arc::downgrade(selected),
                frame: frame.clone(),
            });
        }
        frame
    }
}

pub(super) fn marker_size(world: &World) -> f64 {
    if world.regions.len() <= 128 { 11. } else { 5. }
}

fn raster(
    c: Camera,
    world: &World,
    selection: &Selection,
    stroke: Option<&Stroke>,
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
        let explicit = masks.next_if(|(key, _)| **key == r).map(|(_, mask)| *mask);
        let density = if *present == super::Mask::FULL {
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
            Rgba([203, 239, 62, 242 + (13 * selected / density) as u8])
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewport::Mask;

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
            let image = black_box(cache.get(c, &w, &sel, None));
            timings.push(start.elapsed().as_secs_f64() * 1000.);
            assert_eq!(image.regions, 65536);
        }
        let start = Instant::now();
        for _ in 0..10000 {
            black_box(cache.get(black_box(c), &w, &sel, None));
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
        let w = sample();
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
            let (image, count) = raster(c, &w, &selection, stroke);
            assert_eq!(count, 3);
            image.pixels().any(|p| p[3] >= 242)
        };
        assert!(!highlight(None));
        let stroke = Stroke::new((58000 * 32, 30000 * 32), true, true, &w);
        assert!(highlight(Some(&stroke)));
        assert!(!highlight(None));
        let selected = stroke.finish(&selection).unwrap();
        let (image, _) = raster(c, &w, &selected, None);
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
        let (frame, count) = raster(camera, &w, &selected, None);
        assert_eq!(count, 3);
        assert!(frame.len() <= 4 * 1024 * 1024);
        assert!(frame.pixels().any(|p| p[3] >= 242));
        assert!(frame.pixels().any(|p| (1..242).contains(&p[3])));
        let (x, z) = Region(58000, 30000).chunk(0);
        let p = (
            camera.width * 0.5 + (x as f64 - camera.x) * camera.scale + 2.,
            camera.height * 0.5 + (z as f64 - camera.z) * camera.scale - 2.,
        );
        let hit = camera.pick(p, &w);
        assert_eq!(Region::at(hit.0, hit.1).0, Region(58000, 30000));
        let mut cache = CoverageCache::default();
        let sel = Arc::new(selected);
        let a = cache.get(camera, &w, &sel, None);
        let b = cache.get(camera, &w, &sel, None);
        assert!(Arc::ptr_eq(&a.image, &b.image));
        let c = cache.get(camera, &w, &Arc::new(Selection::default()), None);
        assert!(!Arc::ptr_eq(&a.image, &c.image));
    }
}
