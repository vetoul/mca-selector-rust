use gpui::{Bounds, Pixels, Point, RenderImage, Window, fill, point, px, rgba, size};
use mca_selector::{
    selection::{Mask, Region, Selection},
    world::World,
};
use std::sync::Arc;

#[derive(Clone, Copy)]
pub struct Camera {
    pub x: f64,
    pub z: f64,
    pub scale: f64,
    pub width: f64,
    pub height: f64,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            x: 0.,
            z: 0.,
            scale: 10.,
            width: 900.,
            height: 700.,
        }
    }
}
impl Camera {
    pub fn fit(&mut self, world: &World) {
        if let Some((a, b)) = world.chunk_bounds() {
            self.x = (a.0 + b.0 + 1) as f64 * 0.5;
            self.z = (a.1 + b.1 + 1) as f64 * 0.5;
            self.scale = (self.width / ((b.0 - a.0 + 1) as f64))
                .min(self.height / ((b.1 - a.1 + 1) as f64))
                * 0.94;
            self.scale = self.scale.clamp(0.25, 40.);
        }
    }
    pub fn at(&self, p: (f64, f64)) -> (f64, f64) {
        (
            self.x + (p.0 - self.width * 0.5) / self.scale,
            self.z + (p.1 - self.height * 0.5) / self.scale,
        )
    }
    pub fn chunk_at(&self, p: (f64, f64)) -> (i32, i32) {
        let (x, z) = self.at(p);
        (x.floor() as i32, z.floor() as i32)
    }
    pub fn region_bounds(self) -> [i32; 4] {
        let (x0, z0) = self.at((0., 0.));
        let (x1, z1) = self.at((self.width, self.height));
        [x0, z0, x1, z1].map(|n| (n / 32.).floor() as i32)
    }
    pub fn zoom(&mut self, p: (f64, f64), factor: f64) {
        let (x, z) = self.at(p);
        self.scale = (self.scale * factor).clamp(0.25, 160.);
        let (a, b) = self.at(p);
        self.x += x - a;
        self.z += z - b;
    }
}

/// The camera can move several pixels without changing which regions are
/// on-screen. Share the immutable index and reuse the center-first order
/// until a viewport edge or the camera center crosses a region boundary.
#[derive(Default)]
pub struct Visible {
    world: std::sync::Weak<World>,
    key: Option<[i32; 6]>,
    entries: Vec<(Region, Mask)>,
}

impl Visible {
    pub fn get(&mut self, cam: Camera, world: &Arc<World>) -> &[(Region, Mask)] {
        let [left, top, right, bottom] = cam.region_bounds();
        let key = [
            left,
            top,
            right,
            bottom,
            (cam.x / 32.).floor() as i32,
            (cam.z / 32.).floor() as i32,
        ];
        if self.key == Some(key) && self.world.as_ptr() == Arc::as_ptr(world) {
            return &self.entries;
        }
        self.world = Arc::downgrade(world);
        self.key = Some(key);
        let mut visible = Vec::with_capacity(self.entries.len());
        for x in left..=right {
            for (&region, mask) in world.regions.range(Region(x, top)..=Region(x, bottom)) {
                let dx = region.0 as f64 * 32. + 16. - cam.x;
                let dz = region.1 as f64 * 32. + 16. - cam.z;
                visible.push(((dx * dx + dz * dz) as i64, region, mask));
            }
        }
        visible.sort_unstable_by_key(|&(distance, r, _)| (distance, r));
        self.entries.clear();
        self.entries
            .extend(visible.into_iter().map(|(_, r, mask)| (r, *mask)));
        &self.entries
    }
}

pub fn local(p: Point<Pixels>, bounds: Bounds<Pixels>) -> (f64, f64) {
    (
        f32::from(p.x - bounds.origin.x) as f64,
        f32::from(p.y - bounds.origin.y) as f64,
    )
}

pub struct Tile {
    pub region: Region,
    pub present: Mask,
    pub selected: Mask,
    pub image: Option<Arc<RenderImage>>,
}
#[derive(Clone, Copy)]
pub struct Rect {
    pub start: (i32, i32),
    pub end: (i32, i32),
    pub add: bool,
    pub whole: bool,
}
impl Rect {
    pub fn bounds(self) -> (i32, i32, i32, i32) {
        let (a, b) = self.start;
        let (c, d) = self.end;
        let mask = if self.whole { 31 } else { 0 };
        (
            a.min(c) & !mask,
            b.min(d) & !mask,
            a.max(c) | mask,
            b.max(d) | mask,
        )
    }
    pub fn apply(self, selection: &mut Selection, world: &World) {
        let (x0, z0, x1, z1) = self.bounds();
        for (&r, present) in world
            .regions
            .range(Region(x0 >> 5, i32::MIN)..=Region(x1 >> 5, i32::MAX))
        {
            if r.1 < z0 >> 5 || r.1 > z1 >> 5 {
                continue;
            }
            if self.whole {
                selection.set_mask(
                    r,
                    if self.add {
                        Mask::FULL
                    } else {
                        Mask::default()
                    },
                );
                continue;
            }
            let mut mask = selection.mask(r);
            for i in present.indices() {
                let (x, z) = r.chunk(i);
                if x >= x0 && x <= x1 && z >= z0 && z <= z1 {
                    mask.set(i, self.add);
                }
            }
            selection.set_mask(r, mask);
        }
    }
}

/// Keep only the cells touched by this stroke. Preview masks are combined on
/// visible tiles. A completed stroke creates one undo step independent of the
/// number of pointer events received during the drag.
pub struct Stroke {
    last: (i32, i32),
    whole: bool,
    add: bool,
    touched: Selection,
}
impl Stroke {
    pub fn new(cell: (i32, i32), whole: bool, add: bool, world: &World) -> Self {
        let mut stroke = Self {
            last: cell,
            whole,
            add,
            touched: Selection::default(),
        };
        stroke.extend(cell, world);
        stroke
    }
    pub fn extend(&mut self, cell: (i32, i32), world: &World) {
        let shift = if self.whole { 5 } else { 0 };
        let (mut x, mut z) = (self.last.0 >> shift, self.last.1 >> shift);
        let target = (cell.0 >> shift, cell.1 >> shift);
        self.last = cell;
        let (dx, dz) = (
            (target.0 as i64 - x as i64).abs(),
            -(target.1 as i64 - z as i64).abs(),
        );
        let mut error = dx + dz;
        let step_x = if x < target.0 { 1 } else { -1 };
        let step_z = if z < target.1 { 1 } else { -1 };
        loop {
            if self.whole {
                let r = Region(x, z);
                if world.regions.contains_key(&r) {
                    self.touched.set_mask(r, Mask::FULL)
                }
            } else {
                let (r, i) = Region::at(x, z);
                if world.regions.get(&r).is_some_and(|m| m.contains(i)) {
                    self.touched.set(x, z, true)
                }
            }
            if (x, z) == target {
                break;
            }
            let twice = 2 * error;
            if twice >= dz {
                error += dz;
                x += step_x
            }
            if twice <= dx {
                error += dx;
                z += step_z
            }
        }
    }
    pub fn preview(&self, r: Region, current: Mask) -> Mask {
        let Some(paint) = self.touched.regions.get(&r) else {
            return current;
        };
        if self.add {
            Mask(std::array::from_fn(|i| current.0[i] | paint.0[i]))
        } else {
            current.intersect(paint.inverted())
        }
    }
    pub fn finish(self, base: &Selection) -> Option<Selection> {
        let mut next = None;
        for &r in self.touched.regions.keys() {
            let current = base.mask(r);
            let new = self.preview(r, current);
            if new != current {
                next.get_or_insert_with(|| base.clone()).set_mask(r, new);
            }
        }
        next
    }
}

#[path = "selection_images.rs"]
mod selection_images;
use selection_images::Layer;
pub use selection_images::MaskCache;

pub struct Scene {
    pub mask_cache: std::rc::Rc<std::cell::RefCell<MaskCache>>,
    pub camera: Camera,
    pub tiles: Vec<Tile>,
    pub points: Vec<(i32, i32, u32)>,
    pub preview: Option<Rect>,
    pub paste: Option<(Arc<Selection>, (i32, i32))>,
    pub grid: bool,
    pub hover: Option<(i32, i32)>,
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}
fn quad(win: &mut Window, x: f32, y: f32, w: f32, h: f32, c: u32) {
    win.paint_quad(fill(rect(x, y, w, h), rgba(c)));
}
impl Scene {
    pub fn paint(self, b: Bounds<Pixels>, win: &mut Window) {
        let mut masks = self.mask_cache.borrow_mut();
        let cam = self.camera;
        let s = cam.scale as f32;
        let width = f32::from(b.size.width);
        let height = f32::from(b.size.height);
        let left = f32::from(b.origin.x);
        let top = f32::from(b.origin.y);
        let pos = |x: i32, z: i32| {
            (
                left + width / 2. + ((x as f64 - cam.x) * cam.scale) as f32,
                top + height / 2. + ((z as f64 - cam.z) * cam.scale) as f32,
            )
        };
        let edge = s * 32.;
        let outline = |win: &mut Window, x: f32, y: f32, w: f32, h: f32, color: u32| {
            quad(win, x, y, w, 1., color);
            quad(win, x, y, 1., h, color);
            quad(win, x + w - 1., y, 1., h, color);
            quad(win, x, y + h - 1., w, 1., color);
        };
        for tile in self.tiles {
            let r = tile.region;
            let (x, y) = pos(r.0 * 32, r.1 * 32);
            let bounds = rect(
                x.round(),
                y.round(),
                (x + edge).round() - x.round(),
                (y + edge).round() - y.round(),
            );
            if let Some(image) = tile.image {
                let _ = win.paint_image(bounds, bounds, Default::default(), image, 0, false);
            } else {
                let alpha = 54 + tile.present.len() * 160 / 1024;
                quad(win, x, y, edge, edge, 0x376f_7400 | alpha);
            }
            if self.grid && s >= 4. {
                let line = if s < 8. { 0x06141e1c } else { 0x06141e36 };
                for n in 1..32 {
                    quad(win, (x + s * n as f32).round(), y, 1., edge, line);
                    quad(win, x, (y + s * n as f32).round(), edge, 1., line);
                }
            }
            if self.grid {
                outline(win, x, y, edge, edge, 0xc3ebe956);
            }
            let mask = tile.selected;
            if mask.is_empty() {
                continue;
            }
            if mask == Mask::FULL {
                quad(win, x, y, edge, edge, 0x3ce9cf70);
                outline(win, x, y, edge, edge, 0x70ffecda);
            } else if s < 4. {
                masks.paint(win, bounds, mask, Layer::Selection, s);
            } else {
                for dz in 0..32 {
                    let mut col = 0;
                    while col < 32 {
                        if !mask.contains(dz * 32 + col) {
                            col += 1;
                            continue;
                        }
                        let start = col;
                        while col < 32 && mask.contains(dz * 32 + col) {
                            col += 1;
                        }
                        let a = x + start as f32 * s;
                        let t = y + dz as f32 * s;
                        let w = (col - start) as f32 * s;
                        quad(win, a, t, w, s, 0x27f8d584);
                        if s > 6. {
                            outline(win, a, t, w, s, 0x79fff173);
                        }
                    }
                }
            }
        }
        for (x, z, tint) in self.points {
            let (a, b) = pos(x, z);
            let (x, y) = ((a + s / 2.).round(), (b + s / 2.).round());
            let r = (s / 2.).clamp(2., 5.).round();
            quad(
                win,
                x - r - 1.,
                y - r - 1.,
                r * 2. + 2.,
                r * 2. + 2.,
                0x07131fff,
            );
            quad(win, x - r, y - r, r * 2., r * 2., (tint << 8) | 255);
        }
        if let Some((chunks, (dx, dz))) = self.paste {
            let (x0, z0) = cam.at((0., 0.));
            let (x1, z1) = cam.at((cam.width, cam.height));
            let lo = (x0.floor() as i32 - dx) >> 5;
            let hi = (x1.floor() as i32 - dx) >> 5;
            for (&r, mask) in chunks
                .regions
                .range(Region(lo, i32::MIN)..=Region(hi, i32::MAX))
            {
                if r.1 < ((z0.floor() as i32 - dz) >> 5) || r.1 > ((z1.floor() as i32 - dz) >> 5) {
                    continue;
                }
                let (x, y) = pos(r.0 * 32 + dx, r.1 * 32 + dz);
                if *mask == Mask::FULL {
                    quad(win, x, y, edge, edge, 0xffb53784);
                    outline(win, x, y, edge, edge, 0xffd386ff);
                } else if s < 4. {
                    masks.paint(
                        win,
                        rect(
                            x.round(),
                            y.round(),
                            (x + edge).round() - x.round(),
                            (y + edge).round() - y.round(),
                        ),
                        *mask,
                        Layer::Paste,
                        s,
                    );
                } else {
                    for i in mask.indices() {
                        let (a, b) = r.chunk(i);
                        let (l, t) = pos(a + dx, b + dz);
                        quad(win, l, t, s, s, 0xffb537ab);
                        if s >= 6. {
                            outline(win, l, t, s, s, 0xffda8aff);
                        }
                    }
                }
            }
        } else if let Some(preview) = self.preview {
            let (x, z, a, c) = preview.bounds();
            let (l, t) = pos(x, z);
            let (w, h) = ((a - x + 1) as f32 * s, (c - z + 1) as f32 * s);
            quad(
                win,
                l,
                t,
                w,
                h,
                if preview.add { 0x3cf2cf65 } else { 0xff6f6f80 },
            );
            outline(win, l, t, w, h, 0xffffffff);
        } else if let Some((x, z)) = self.hover {
            let whole = s < 4.;
            let (l, t) = if whole {
                pos(x & !31, z & !31)
            } else {
                pos(x, z)
            };
            let len = if whole { edge } else { s };
            outline(win, l, t, len, len, 0xfffffff0);
        }
        masks.finish(win);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn freehand_stroke_is_continuous_and_invertible_across_region_zero() {
        let world = World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 2048,
            regions: [(Region(-1, 0), Mask::FULL), (Region(0, 0), Mask::FULL)].into(),
        };
        let mut stroke = Stroke::new((-5, 0), false, true, &world);
        stroke.extend((5, 10), &world);
        let drawn = stroke.finish(&Selection::default()).unwrap();
        assert_eq!(world.count_selected(&drawn), 11);
        for i in 0..=10 {
            assert!(drawn.contains(i - 5, i))
        }
        let mut remove = Stroke::new((5, 10), false, false, &world);
        remove.extend((-5, 0), &world);
        assert_eq!(remove.finish(&drawn).unwrap(), Selection::default());
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        let mut regions = Stroke::new((-60, 1), true, false, &world);
        regions.extend((33, 4), &world);
        let erased = regions.finish(&all).unwrap();
        assert_eq!(world.count_selected(&erased), 0);
        assert!(erased.contains(33, 4));
        assert!(
            Stroke::new((0, 0), false, true, &world)
                .finish(&all)
                .is_none()
        );
    }
    #[test]
    #[ignore = "manual timing of the visible region list, excludes paint and I/O"]
    fn visible_region_cost() {
        use std::{hint::black_box, time::Instant};
        let w = Arc::new(World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 4194304,
            regions: (-32..32)
                .flat_map(|x| (-32..32).map(move |z| (Region(x, z), Mask::FULL)))
                .collect(),
        });
        let mut visible = Visible::default();
        for scale in [0.4, 0.67, 1.7, 8.0] {
            let mut cam = Camera {
                width: 1008.,
                height: 724.,
                scale,
                ..Camera::default()
            };
            let mut count = 0;
            let start = Instant::now();
            for frame in 0..1000 {
                // Twenty pointer frames between pans of one region.
                cam.x = (frame / 20) as f64 * 32. - 800.;
                count += black_box(visible.get(black_box(cam), black_box(&w)))
                    .iter()
                    .map(|&(_, mask)| u64::from(black_box(mask).len()))
                    .sum::<u64>();
            }
            eprintln!(
                "scale={scale} chunks={count} us/frame={:.2}",
                start.elapsed().as_secs_f64() * 1000.
            );
        }
    }
    #[test]
    fn visible_regions_handle_negative_edges_and_new_worlds() {
        let mut visible = Visible::default();
        let mut w = Arc::new(World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 2048,
            regions: [(Region(-1, 0), Mask::FULL), (Region(0, 0), Mask::FULL)].into(),
        });
        let mut cam = Camera {
            width: 64.,
            height: 64.,
            x: -16.5,
            z: 16.,
            scale: 2.,
        };
        assert_eq!(visible.get(cam, &w), &[(Region(-1, 0), Mask::FULL)]);
        cam.x += 1.;
        assert_eq!(visible.get(cam, &w).len(), 2);
        let next = World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 0,
            regions: Default::default(),
        };
        w = Arc::new(next);
        assert!(visible.get(cam, &w).is_empty());
    }

    #[test]
    fn anchored_zoom_and_region_drag() {
        let mut cam = Camera::default();
        let p = (97., 80.);
        let before = cam.at(p);
        cam.zoom(p, 3.7);
        assert!((cam.at(p).0 - before.0).abs() < 1e-9 && (cam.at(p).1 - before.1).abs() < 1e-9);
        let r = Rect {
            start: (-1, -1),
            end: (0, 1),
            add: true,
            whole: true,
        };
        assert_eq!(r.bounds(), (-32, -32, 31, 31));
    }
}
