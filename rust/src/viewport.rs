use gpui::{Bounds, Pixels, Point, RenderImage, Window, fill, point, px, rgba, size};
use mca_selector::{
    selection::{Mask, Region, Selection},
    world::World,
};
use std::sync::Arc;

#[path = "background.rs"]
mod background;
pub use background::Backdrop;

#[path = "coverage.rs"]
mod coverage;
pub use coverage::{Coverage, CoverageCache};

pub const MAX_TERRAIN: usize = 8192;
pub const TERRAIN_SCALE: f64 = 0.25;

#[path = "grid.rs"]
mod grid;
pub use grid::Grid;

#[derive(Clone, Copy, PartialEq)]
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
    fn min_scale(self) -> f64 {
        // Keep chunk coordinates and paste offsets representable even
        // when the viewport stretches far beyond both world borders.
        (self.width.max(self.height) / 1_000_000_000.).max(1e-6)
    }
    pub fn constrain(&mut self) {
        self.scale = self.scale.clamp(self.min_scale(), 160.);
        self.x = self.x.clamp(-128_000_032., 128_000_032.);
        self.z = self.z.clamp(-128_000_032., 128_000_032.);
    }
    pub fn fit(&mut self, world: &World) {
        if let Some((a, b)) = world.chunk_bounds() {
            self.x = (a.0 + b.0 + 1) as f64 * 0.5;
            self.z = (a.1 + b.1 + 1) as f64 * 0.5;
            self.scale = (self.width / ((b.0 - a.0 + 1) as f64))
                .min(self.height / ((b.1 - a.1 + 1) as f64))
                * 0.94;
            self.scale = self.scale.clamp(self.min_scale(), 40.);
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
    /// A region in the overview can occupy less than one screen pixel.
    /// Let the full marker act as a target and focus a real chunk in it.
    pub fn pick(&self, p: (f64, f64), world: &World) -> (i32, i32) {
        let cell = self.chunk_at(p);
        if self.scale >= TERRAIN_SCALE {
            return cell;
        }
        let (r, i) = Region::at(cell.0, cell.1);
        if world.regions.get(&r).is_some_and(|mask| mask.contains(i)) {
            return cell;
        }
        let reach =
            (coverage::marker_size(world) * 0.5 + 1.).max(self.width.max(self.height) / 1024. + 1.);
        let lo = self.chunk_at((p.0 - reach, p.1 - reach));
        let hi = self.chunk_at((p.0 + reach, p.1 + reach));
        let (x, z) = self.at(p);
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

    pub fn region_mode(self) -> bool {
        self.scale < 4.
    }
    pub fn reset_zoom(&mut self, focus: Option<(i32, i32)>) {
        if self.region_mode()
            && let Some((x, z)) = focus
        {
            self.x = f64::from(x) + 0.5;
            self.z = f64::from(z) + 0.5;
        }
        self.scale = 16.;
    }
    pub fn region_bounds(self) -> [i32; 4] {
        self.source_bounds((0, 0))
    }

    fn source_bounds(self, (dx, dz): (i32, i32)) -> [i32; 4] {
        let (x0, z0) = self.at((0., 0.));
        let (x1, z1) = self.at((self.width, self.height));
        // Keep the subtraction wide. An invalid placement must still render
        // an ordered viewport while the user drags it back into range.
        let (dx, dz) = (f64::from(dx), f64::from(dz));
        [x0 - dx, z0 - dz, x1 - dx, z1 - dz].map(|n| (n / 32.).floor() as i32)
    }
    pub fn zoom(&mut self, p: (f64, f64), factor: f64) {
        let (x, z) = self.at(p);
        self.scale = (self.scale * factor).clamp(self.min_scale(), 160.);
        let (a, b) = self.at(p);
        self.x += x - a;
        self.z += z - b;
        self.constrain();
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
    // Half-open region rectangles. Adjacent empty columns share a single quad.
    missing: Arc<Vec<[i32; 4]>>,
}

fn gap(gaps: &mut Vec<[i32; 4]>, x: i32, top: i32, end: i32) {
    if top >= end {
        return;
    }
    if let Some(last) = gaps.last_mut()
        && last[2] == x
        && last[1] == top
        && last[3] == end
    {
        last[2] += 1;
    } else {
        gaps.push([x, top, x + 1, end]);
    }
}

impl Visible {
    pub fn missing(&self) -> Arc<Vec<[i32; 4]>> {
        self.missing.clone()
    }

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
        if Arc::strong_count(&self.missing) > 1 {
            self.missing = Arc::default();
        }
        let gaps = Arc::make_mut(&mut self.missing);
        gaps.clear();
        'columns: for x in left..=right {
            let mut start = top;
            for (&region, mask) in world.regions.range(Region(x, top)..=Region(x, bottom)) {
                gap(gaps, x, start, region.1);
                start = region.1 + 1;
                let dx = region.0 as f64 * 32. + 16. - cam.x;
                let dz = region.1 as f64 * 32. + 16. - cam.z;
                visible.push(((dx * dx + dz * dz) as i64, region, mask));
                if visible.len() > MAX_TERRAIN {
                    gaps.clear();
                    break 'columns;
                }
            }
            gap(gaps, x, start, bottom + 1);
        }
        if visible.len() <= MAX_TERRAIN {
            visible.sort_unstable_by_key(|&(distance, r, _)| (distance, r));
        }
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
#[path = "selection_edit.rs"]
mod selection_edit;
pub use selection_edit::SelectionEdit;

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
    pub fn finish(self, base: &Selection, world: &World) -> Option<SelectionEdit> {
        let (x0, z0, x1, z1) = self.bounds();
        let regions = world
            .regions
            .range(Region(x0 >> 5, z0 >> 5)..=Region(x1 >> 5, z1 >> 5))
            .filter_map(|(&r, &present)| {
                if r.1 < z0 >> 5 || r.1 > z1 >> 5 {
                    return None;
                }
                // Region selections include empty slots in the CSV. Chunk
                // selections only change occupied slots, even on the edges.
                let paint = if self.whole {
                    Mask::FULL
                } else {
                    let (x, z) = r.chunk(0);
                    let left = x0.saturating_sub(x).max(0);
                    let right = x1.saturating_sub(x).min(31);
                    let top = z0.saturating_sub(z).max(0) as usize;
                    let bottom = z1.saturating_sub(z).min(31) as usize;
                    let columns = (u32::MAX << left) & (u32::MAX >> (31 - right));
                    let mut rows = [0u32; 32];
                    rows[top..=bottom].fill(columns);
                    present.intersect(Mask(std::array::from_fn(|i| {
                        u64::from(rows[2 * i]) | (u64::from(rows[2 * i + 1]) << 32)
                    })))
                };
                Some((r, paint))
            });
        if self.whole && base.regions.is_empty() {
            // The first overview drag can cover the entire world. Keep the
            // previous empty state for undo instead of a second set of masks.
            if self.add == base.inverted {
                return None;
            }
            let next = Selection {
                inverted: base.inverted,
                regions: regions.collect(),
            };
            return (!next.regions.is_empty()).then(|| SelectionEdit::Replace(Arc::new(next)));
        }
        if self.whole && self.add == base.inverted {
            let area = (i64::from(x1 >> 5) - i64::from(x0 >> 5) + 1)
                * (i64::from(z1 >> 5) - i64::from(z0 >> 5) + 1);
            let n = base.regions.len();
            // Avoid scanning a large selection to erase a small rectangle.
            if area >= n.div_ceil(2) as i64 && world.regions.len() <= n.saturating_mul(4) {
                return SelectionEdit::erase_regions(base, regions);
            }
        }
        SelectionEdit::paint(base, self.add, regions)
    }
}

fn on_line(a: (i32, i32), b: (i32, i32), p: (i32, i32)) -> bool {
    let dx = i64::from(b.0) - i64::from(a.0);
    let dz = i64::from(b.1) - i64::from(a.1);
    let x = i64::from(p.0) - i64::from(a.0);
    let z = i64::from(p.1) - i64::from(a.1);
    if !(0.min(dx)..=0.max(dx)).contains(&x) || !(0.min(dz)..=0.max(dz)).contains(&z) {
        return false;
    }
    if dx.abs() >= dz.abs() {
        dx == 0 || z.abs() == (x.abs() * dz.abs() + dx.abs() / 2) / dx.abs()
    } else {
        x.abs() == (z.abs() * dx.abs() + dz.abs() / 2) / dz.abs()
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
        // At distant zoom a single pointer move can cross millions of
        // empty regions. Check occupied cells against the same rounded
        // Bresenham line when the world is sparser than the stroke.
        if self.whole && dx.max(-dz) > 2048 && dx.max(-dz) as usize > world.regions.len() {
            for &r in world.regions.keys() {
                if on_line((x, z), target, (r.0, r.1)) {
                    self.touched.set_mask(r, Mask::FULL);
                }
            }
            return;
        }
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
    pub fn finish(self, base: &Selection) -> Option<SelectionEdit> {
        SelectionEdit::paint(base, self.add, self.touched.regions.into_iter())
    }
}

#[path = "paste_overview.rs"]
mod paste_overview;

#[path = "selection_images.rs"]
mod selection_images;
use selection_images::Layer;
pub use selection_images::MaskCache;

/// Selection colors in GPUI's packed RRGGBBAA representation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Highlights {
    pub chunk: u32,
    pub region: u32,
    pub paste: u32,
}

impl Default for Highlights {
    fn default() -> Self {
        Self {
            chunk: 0x27f8d594,
            region: 0x3ce9cf70,
            paste: 0xffb537ac,
        }
    }
}

fn border_color(fill: u32) -> u32 {
    let [r, g, b, a] = fill.to_be_bytes();
    let lighten = |c: u8| c + (255 - c) / 3;
    u32::from_be_bytes([lighten(r), lighten(g), lighten(b), a.saturating_mul(2)])
}

pub struct Scene {
    pub highlights: Highlights,
    pub background: Backdrop,
    pub smooth: bool,
    pub header_color: Option<u32>,
    pub mask_cache: std::rc::Rc<std::cell::RefCell<MaskCache>>,
    pub camera: Camera,
    pub tiles: Vec<Tile>,
    pub coverage: Option<Coverage>,
    pub missing: Option<Arc<Vec<[i32; 4]>>>,
    pub points: Vec<(i32, i32, u32)>,
    pub preview: Option<Rect>,
    pub paste: Option<(Arc<Selection>, (i32, i32))>,
    pub grid: Grid,
    pub hover: Option<(i32, i32)>,
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}
fn quad(win: &mut Window, x: f32, y: f32, w: f32, h: f32, c: u32) {
    win.paint_quad(fill(rect(x, y, w, h), rgba(c)));
}
/// Paint whole horizontal runs with sharp, shared pixel boundaries.
/// At large magnifications a filtered 32×32 mask would blend adjacent
/// chunks and sample beyond the edges of the texture atlas.
fn spans(mask: Mask, mut visit: impl FnMut(u32, u32, u32)) {
    for z in 0..32u32 {
        let mut row = (mask.0[(z / 2) as usize] >> ((z & 1) * 32)) as u32;
        while row != 0 {
            let first = row.trailing_zeros();
            let end = first + (row >> first).trailing_ones();
            visit(z, first, end);
            row &= u32::MAX.checked_shl(end).unwrap_or(0);
        }
    }
}
/// Merge touching region markers into rectangular runs at overview zoom.
/// Region keys are ordered by X then Z. Only extend across a column edge
/// when its visible vertical extent matches, so holes stay transparent.
fn overview_runs(regions: impl Iterator<Item = Region>, mut paint: impl FnMut([i32; 4])) {
    let mut regions = regions.peekable();
    let mut run: Option<[i32; 4]> = None;
    while let Some(Region(x, top)) = regions.next() {
        let mut bottom = top;
        while regions.next_if_eq(&Region(x, bottom + 1)).is_some() {
            bottom += 1;
        }
        if let Some([_, start, right, end]) = &mut run
            && *right + 1 == x
            && *start == top
            && *end == bottom
        {
            *right = x;
            continue;
        }
        if let Some(done) = run.replace([x, top, x, bottom]) {
            paint(done);
        }
    }
    if let Some(done) = run {
        paint(done);
    }
}

impl Scene {
    pub fn paint(self, b: Bounds<Pixels>, win: &mut Window) {
        let sampling = if self.smooth {
            gpui::ImageSampling::Linear
        } else {
            gpui::ImageSampling::Nearest
        };
        self.background.paint(b, win);
        let mut masks = self.mask_cache.borrow_mut();
        let cam = self.camera;
        let colors = self.highlights;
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
        if let Some(coverage) = self.coverage {
            let _ = win.paint_image(b, b, Default::default(), coverage.image, 0, false);
        }
        if let Some(gaps) = self.missing {
            for &[x0, z0, x1, z1] in gaps.iter() {
                let (x, y) = pos(x0 * 32, z0 * 32);
                let (right, bottom) = pos(x1 * 32, z1 * 32);
                let (x, y) = (x.round(), y.round());
                quad(win, x, y, right.round() - x, bottom.round() - y, 0x333333ff);
            }
        }
        for tile in self.tiles {
            let r = tile.region;
            let (x, y) = pos(r.0 * 32, r.1 * 32);
            let bounds = rect(
                x.round(),
                y.round(),
                (x + edge).round() - x.round(),
                (y + edge).round() - y.round(),
            );
            let runs = |win: &mut Window, mask, tint, border| {
                spans(mask, |row, start, end| {
                    let a = (x + start as f32 * s).round();
                    let t = (y + row as f32 * s).round();
                    let w = (x + end as f32 * s).round() - a;
                    let h = (y + (row + 1) as f32 * s).round() - t;
                    quad(win, a, t, w, h, tint);
                    if border {
                        outline(win, a, t, w, h, border_color(tint));
                    }
                });
            };
            if let Some(color) = self.header_color {
                if tile.present == Mask::FULL {
                    win.paint_quad(fill(bounds, rgba((color << 8) | 255)));
                } else if s >= 2. {
                    runs(win, tile.present, (color << 8) | 255, false);
                } else if !tile.present.is_empty() {
                    masks.paint(win, bounds, tile.present, Layer::Presence(color), s);
                }
            } else if let Some(image) = tile.image {
                let _ = win.paint_image_with_options(
                    bounds,
                    bounds,
                    Default::default(),
                    image,
                    0,
                    gpui::ImagePaintOptions {
                        sampling,
                        grayscale: false,
                    },
                );
            } else {
                let alpha = 54 + tile.present.len() * 160 / 1024;
                quad(win, x, y, edge, edge, 0x376f_7400 | alpha);
            }
            let mask = tile.selected;
            if mask.is_empty() {
                continue;
            }
            if mask == Mask::FULL {
                quad(win, x, y, edge, edge, colors.region);
                outline(win, x, y, edge, edge, border_color(colors.region));
            } else if s < 4. {
                masks.paint(win, bounds, mask, Layer::Highlight(colors.chunk), s);
            } else {
                runs(win, mask, colors.chunk, s > 6.);
            }
        }
        self.grid.paint(win, cam, (left, top), (width, height));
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
        if self.paste.is_none() || s >= TERRAIN_SCALE as f32 {
            masks.paste = Default::default();
        }
        if let Some((chunks, (dx, dz))) = self.paste {
            let [lo, top, hi, bottom] = cam.source_bounds((dx, dz));
            let visible = chunks
                .regions
                .range(Region(lo, i32::MIN)..=Region(hi, i32::MAX))
                .filter(|(r, _)| (top..=bottom).contains(&r.1));
            if s < TERRAIN_SCALE as f32 {
                // The old individual squares overlapped below three pixels
                // per region. Apply the minimum size to the outside edges.
                let pad = (3. - edge).max(0.) / 2.;
                overview_runs(visible.map(|(&r, _)| r), |[a, b, c, d]| {
                    let (x, y) = pos(a * 32 + dx, b * 32 + dz);
                    let w = (c - a + 1) as f32 * edge;
                    let h = (d - b + 1) as f32 * edge;
                    let area = [x - pad, y - pad, w + 2. * pad, h + 2. * pad];
                    #[cfg(all(windows, test))]
                    if masks.reference_paste {
                        let [x, y, w, h] = area;
                        quad(win, x, y, w, h, colors.paste);
                        return;
                    }
                    masks.paste.push(win, area, colors.paste);
                });
                masks.paste.flush(win, colors.paste);
            } else {
                for (&r, mask) in visible {
                    let (x, y) = pos(r.0 * 32 + dx, r.1 * 32 + dz);
                    if *mask == Mask::FULL {
                        quad(win, x, y, edge, edge, colors.paste);
                        outline(win, x, y, edge, edge, border_color(colors.paste));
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
                            Layer::Highlight(colors.paste),
                            s,
                        );
                    } else {
                        for i in mask.indices() {
                            let (a, b) = r.chunk(i);
                            let (l, t) = pos(a + dx, b + dz);
                            quad(win, l, t, s, s, colors.paste);
                            if s >= 6. {
                                outline(win, l, t, s, s, border_color(colors.paste));
                            }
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
                if preview.add {
                    colors.chunk
                } else {
                    0xff6f6f80
                },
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
            let pad = (4. - len).max(0.) / 2.;
            outline(
                win,
                l - pad,
                t - pad,
                len + 2. * pad,
                len + 2. * pad,
                0xfffffff0,
            );
        }
        masks.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn occupied_spans_stop_at_each_rows_last_chunk() {
        let mut m = Mask::default();
        for i in [0, 1, 5, 31, 32, 63, 1023] {
            m.set(i, true);
        }
        let mut rows = vec![];
        spans(m, |z, start, end| rows.push((z, start, end)));
        assert_eq!(
            rows,
            [
                (0, 0, 2),
                (0, 5, 6),
                (0, 31, 32),
                (1, 0, 1),
                (1, 31, 32),
                (31, 31, 32)
            ]
        );
        let mut count = 0;
        spans(Mask::FULL, |z, start, end| {
            assert_eq!((z, start, end), (count, 0, 32));
            count += 1;
        });
        assert_eq!(count, 32);
        spans(Mask::default(), |_, _, _| panic!("empty row was painted"));
    }

    #[test]
    fn region_zoom_targets_the_cursor_and_detail_zoom_keeps_the_center() {
        let mut cam = Camera {
            scale: 1.,
            ..Default::default()
        };
        cam.reset_zoom(Some((-123, 567)));
        assert_eq!((cam.x, cam.z, cam.scale), (-122.5, 567.5, 16.));
        cam.reset_zoom(Some((0, 0)));
        assert_eq!((cam.x, cam.z), (-122.5, 567.5));
    }

    #[test]
    fn freehand_stroke_is_continuous_and_invertible_across_region_zero() {
        let world = World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            revision: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 2048,
            regions: [(Region(-1, 0), Mask::FULL), (Region(0, 0), Mask::FULL)].into(),
        };
        let mut stroke = Stroke::new((-5, 0), false, true, &world);
        stroke.extend((5, 10), &world);
        let apply = |stroke: Stroke, base: &Selection| {
            let mut next = Arc::new(base.clone());
            let mut count = world.count_selected(base);
            stroke
                .finish(base)
                .unwrap()
                .swap(&mut next, &mut count, Some(&world));
            assert_eq!(count, world.count_selected(&next));
            Arc::unwrap_or_clone(next)
        };
        let drawn = apply(stroke, &Selection::default());
        assert_eq!(world.count_selected(&drawn), 11);
        for i in 0..=10 {
            assert!(drawn.contains(i - 5, i))
        }
        let mut remove = Stroke::new((5, 10), false, false, &world);
        remove.extend((-5, 0), &world);
        assert_eq!(apply(remove, &drawn), Selection::default());
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        let mut regions = Stroke::new((-60, 1), true, false, &world);
        regions.extend((33, 4), &world);
        let erased = apply(regions, &all);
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
            revision: Default::default(),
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
            revision: Default::default(),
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
            revision: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 0,
            regions: Default::default(),
        };
        w = Arc::new(next);
        assert!(visible.get(cam, &w).is_empty());
    }

    #[test]
    fn missing_region_runs_partition_the_visible_grid_and_stay_bound_to_their_frame() {
        let mut visible = Visible::default();
        let w = Arc::new(World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            revision: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 0,
            // Even a region containing no chunks is a file, not a gap.
            regions: (-9..9)
                .flat_map(|x| {
                    (-12..12)
                        .filter(move |z| (x * 17 + z * 7) % 5 == 0)
                        .map(move |z| (Region(x, z), Mask::default()))
                })
                .collect(),
        });
        let mut cam = Camera {
            width: 800.,
            height: 625.,
            x: -0.1,
            z: -10.,
            scale: 1.,
        };
        visible.get(cam, &w);
        let first = visible.missing();
        for scale in [0.25, 0.7, 1., 3.4, 17., 160.] {
            for center in [-330.5, -64., -31.9, -0.1, 0., 32., 299.5] {
                cam.x = center;
                cam.z = center * -0.9;
                cam.scale = scale;
                let regions = visible.get(cam, &w).len();
                let [left, top, right, bottom] = cam.region_bounds();
                let runs = visible.missing();
                let mut gaps = std::collections::BTreeSet::new();
                for &[x0, z0, x1, z1] in runs.iter() {
                    assert!(left <= x0 && x0 < x1 && x1 <= right + 1);
                    assert!(top <= z0 && z0 < z1 && z1 <= bottom + 1);
                    for x in x0..x1 {
                        for z in z0..z1 {
                            assert!(!w.regions.contains_key(&Region(x, z)));
                            assert!(gaps.insert((x, z)));
                        }
                    }
                }
                assert_eq!(
                    gaps.len() + regions,
                    ((right - left + 1) * (bottom - top + 1)) as usize
                );
                if regions == 0 {
                    assert_eq!(runs.len(), 1);
                }
                visible.get(cam, &w);
                assert!(Arc::ptr_eq(&runs, &visible.missing()));
            }
        }
        cam.x = 1_000_000.;
        cam.scale = TERRAIN_SCALE;
        visible.get(cam, &w);
        assert_eq!(visible.missing().len(), 1);
        assert!(first.len() > 1);
    }

    #[test]
    fn fit_keeps_remote_outposts_on_screen() {
        let world = World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            revision: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 2048,
            regions: [
                (Region(-58000, -30000), Mask::FULL),
                (Region(58000, 30000), Mask::FULL),
            ]
            .into(),
        };
        let mut camera = Camera::default();
        camera.fit(&world);
        let [left, top, right, bottom] = camera.region_bounds();
        for r in world.regions.keys() {
            assert!(
                (left..=right).contains(&r.0) && (top..=bottom).contains(&r.1),
                "{r:?} outside {:?}",
                camera.region_bounds()
            );
        }
    }

    #[test]
    fn sparse_stroke_agrees_with_incremental_brush_in_all_directions() {
        let mut world = World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            revision: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 0,
            regions: Default::default(),
        };
        for x in -7..=7 {
            for z in -7..=7 {
                world.regions.insert(Region(x, z), Mask::FULL);
            }
        }
        for &Region(x, z) in world.regions.keys() {
            let mut stroke = Stroke::new((0, 0), true, true, &world);
            stroke.extend((32 * x, 32 * z), &world);
            for &r in world.regions.keys() {
                assert_eq!(
                    stroke.touched.regions.contains_key(&r),
                    on_line((0, 0), (x, z), (r.0, r.1))
                );
            }
        }
        let mut far = Stroke::new((-16_000_000, -8_000_000), true, true, &world);
        far.extend((16_000_000, 8_000_000), &world);
        assert!(far.touched.regions.contains_key(&Region(0, 0)));
        assert!(far.touched.regions.contains_key(&Region(-4, -2)));
        assert!(!far.touched.regions.contains_key(&Region(-4, 2)));
    }

    #[test]
    fn overview_coalesces_rectangles_without_filling_holes() {
        use std::collections::BTreeSet;
        let square = (-128..128).flat_map(|x| (-128..128).map(move |z| Region(x, z)));
        let mut rectangles = Vec::new();
        overview_runs(square.clone(), |rect| rectangles.push(rect));
        assert_eq!(rectangles, [[-128, -128, 127, 127]]);
        let sparse: BTreeSet<_> = square
            .filter(|&Region(x, z)| (x * x + z * z) % 31 > 3 && x != 9 && z != -60)
            .collect();
        let mut drawn = BTreeSet::new();
        overview_runs(sparse.iter().copied(), |[left, top, right, bottom]| {
            for x in left..=right {
                for z in top..=bottom {
                    assert!(drawn.insert(Region(x, z)), "regions drawn twice");
                }
            }
        });
        assert_eq!(drawn, sparse);
    }

    #[test]
    fn off_map_paste_still_has_ordered_region_bounds() {
        let camera = Camera::default();
        for (dx, dz) in [
            (i32::MIN, i32::MAX),
            (i32::MAX, i32::MIN),
            (-1, 32),
            (33, -57),
        ] {
            let [x, z, a, b] = camera.source_bounds((dx, dz));
            for (p, expected) in [((0., 0.), (x, z)), ((camera.width, camera.height), (a, b))] {
                let (cx, cz) = camera.chunk_at(p);
                assert_eq!(
                    expected,
                    (
                        ((i64::from(cx) - i64::from(dx)) >> 5) as i32,
                        ((i64::from(cz) - i64::from(dz)) >> 5) as i32
                    )
                );
            }
            assert!(x <= a && z <= b);
        }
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
