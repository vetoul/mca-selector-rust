//! Draw a screen-sized overview when a whole region fits under eight
//! pixels or the viewport would require too many individual textures.
use super::{Camera, Highlights, Mask, Region, RenderImage, Selection, Stroke, World};
use image::RgbaImage;
use std::sync::{Arc, Weak};

#[derive(Clone)]
pub struct Coverage {
    pub image: Arc<RenderImage>,
    pub regions: usize,
}

#[path = "coverage_runs.rs"]
mod runs;
use runs::Runs;

struct Entry {
    camera: Camera,
    frame: Coverage,
    colors: [u32; 2],
}

#[derive(Default)]
pub struct CoverageCache {
    include_empty: bool,
    world: Weak<World>,
    selected: Weak<Selection>,
    frame: Option<Entry>,
    runs: Runs,
}

impl CoverageCache {
    /// None requests an index scan. A covered miss returns the raw cell.
    /// Selection and color changes never alter which regions are occupied.
    pub(super) fn pick(
        &self,
        world: &World,
        bounds: [i32; 4],
        point: (f64, f64),
        cell: (i32, i32),
    ) -> Option<(i32, i32)> {
        if !std::ptr::eq(self.world.as_ptr(), world) || !self.runs.covers(bounds) {
            return None;
        }
        let Some(region) = self.runs.nearest(bounds, point) else {
            return Some(cell);
        };
        Some(region.chunk(world.regions.get(&region)?.indices().next()?))
    }

    pub fn set_include_empty(&mut self, include: bool) {
        if self.include_empty != include {
            self.include_empty = include;
            self.frame = None;
        }
    }

    pub fn get(
        &mut self,
        camera: Camera,
        world: &Arc<World>,
        selected: &Arc<Selection>,
        stroke: Option<&Stroke>,
        highlights: Highlights,
    ) -> Coverage {
        let colors = [highlights.chunk >> 8, highlights.region >> 8];
        if self.world.as_ptr() != Arc::as_ptr(world)
            || self.selected.as_ptr() != Arc::as_ptr(selected)
        {
            self.world = Arc::downgrade(world);
            self.selected = Arc::downgrade(selected);
            self.frame = None;
            self.runs = Runs::default();
        }
        // A live stroke uses the committed runs without replacing the
        // cached image. Cancelling it can immediately restore that image.
        if stroke.is_none()
            && let Some(old) = &self.frame
            && old.camera == camera
            && old.colors == colors
        {
            return old.frame.clone();
        }
        let (mut pixels, regions) =
            project(camera, world, selected, stroke, colors, &mut self.runs);
        if self.include_empty {
            super::empty_highlights::overview(&mut pixels, camera, selected, stroke, colors);
        }
        let frame = Coverage {
            image: Arc::new(RenderImage::new([image::Frame::new(pixels)])),
            regions,
        };
        if stroke.is_none() {
            self.frame = Some(Entry {
                camera,
                frame: frame.clone(),
                colors,
            });
        }
        frame
    }
}

pub(super) fn marker_size(world: &World) -> f64 {
    if world.regions.len() <= 128 { 11. } else { 5. }
}

fn project(
    c: Camera,
    world: &World,
    selection: &Selection,
    stroke: Option<&Stroke>,
    colors: [u32; 2],
    runs: &mut Runs,
) -> (RgbaImage, usize) {
    // At most 4 MiB of BGRA regardless of the world size or display DPI.
    let ratio = (1024. / c.width.max(c.height)).min(1.);
    let width = (c.width * ratio).round().max(1.) as u32;
    let height = (c.height * ratio).round().max(1.) as u32;
    let mut frame = RgbaImage::new(width, height);
    let edge = 32. * c.scale;
    let extent = edge.max(marker_size(world));
    let span = |region: i32, center: f64, size: u32, length: f64| {
        let x = (f64::from(region) * 32. + 16. - center) * c.scale;
        let point = (x / length + 0.5) * f64::from(size);
        let half = (extent * f64::from(size) / length * 0.5).max(1.);
        let pixel = |p: f64| (p.round() as u32).min(size);
        pixel(point - half)..pixel(point + half)
    };
    // Order the channels for GPUI's BGRA textures. Every intensity
    // corresponds to exactly one color for this frame.
    let color = |alpha: u8| match alpha {
        242.. => {
            let [b, g, r, _] = colors[usize::from(alpha == 255)].to_le_bytes();
            [b, g, r, alpha]
        }
        240 => [252, 184, 108, 240],
        _ => [154, 151, 71, alpha],
    };
    let pixels = frame.as_mut().as_chunks_mut::<4>().0;
    let mut column = None;
    // Merge a run into one rectangle only with clear overlap. When two
    // floating-point edges just meet, round both independently as before.
    let overlap = (extent - edge) * f64::from(height) >= 0.5 * c.height;
    let count = runs.visit(
        world,
        selection,
        stroke,
        c.region_bounds(),
        |x, first, last, alpha| {
            let (_, start, end) = match column {
                Some(previous @ (prev, _, _)) if prev == x => previous,
                _ => {
                    let columns = span(x, c.x, width, c.width);
                    let next = (x, columns.start as usize, columns.end as usize);
                    column = Some(next);
                    next
                }
            };
            let value = color(alpha);
            let mut fill = |rows: std::ops::Range<u32>| {
                for z in rows {
                    let base = (width * z) as usize;
                    for pixel in &mut pixels[base + start..base + end] {
                        if pixel[3] < alpha {
                            *pixel = value;
                        }
                    }
                }
            };
            if overlap && first != last {
                fill(
                    span(first, c.z, height, c.height).start..span(last, c.z, height, c.height).end,
                );
            } else {
                for z in first..=last {
                    fill(span(z, c.z, height, c.height));
                }
            }
        },
    );
    (frame, count)
}

#[cfg(test)]
#[path = "coverage_tests.rs"]
mod tests;
