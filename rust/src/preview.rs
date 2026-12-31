//! Choose how many source blocks each preview pixel covers. A 512-square
//! tile costs a MiB of raw pixels. Reserve space for visible terrain
//! first and reuse remaining space for nearby tiles during navigation.
use super::*;

use viewport::{Coverage, MAX_TERRAIN, TERRAIN_SCALE};
pub(super) const MAX_DETAIL: usize = 64;
const PIXELS: usize = mca_selector::tiles::WIDTH.pow(2);

/// Raw pixels retained by the map. Excludes staging buffers, the GPU
/// atlas, overlay values and the independent SQLite disk cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Budget {
    MiB32 = 32,
    #[default]
    MiB64 = 64,
    MiB128 = 128,
    MiB256 = 256,
}

impl Budget {
    pub const ALL: [Self; 4] = [Self::MiB32, Self::MiB64, Self::MiB128, Self::MiB256];

    pub fn pixels(self) -> usize {
        self as usize * PIXELS
    }
}

#[derive(Clone, Copy)]
struct Plan {
    stride: usize,
    batch: usize,
}
impl Plan {
    fn new(count: usize, scale: f64, budget: Budget) -> Option<Self> {
        if count > MAX_TERRAIN {
            return None;
        }
        if count <= MAX_DETAIL.min(budget as usize) {
            return Some(Self {
                stride: 1,
                batch: 1,
            });
        }
        // Cover a chunk with at least one pixel. Avoid sampling many
        // more columns than the display can resolve at this scale.
        let stride = [2, 4, 8, 16].into_iter().find(|&n| {
            let pixels = PIXELS / n / n * count;
            if n == 16 {
                // All 8,192 visible regions fit in the smallest setting.
                pixels <= budget.pixels()
            } else {
                pixels <= budget.pixels() / 2 && scale * n as f64 >= 12.
            }
        })?;
        Some(Self {
            stride,
            batch: if count > 2048 { 16 } else { stride.min(8) },
        })
    }
    // The first reply makes the overlay visible. Avoid waiting for a full
    // batch per worker, then resume normal batching for throughput.
    fn for_view(mut self, initial_overlay: bool) -> Self {
        if initial_overlay && self.batch == 16 {
            self.batch = 1;
        }
        self
    }
    fn workers(self, workers: usize, overlay: bool, budget: Budget) -> usize {
        // Coarse tiles have tiny upload buffers and no high-resolution atlas.
        // Leave at least half of a large Rayon pool free for filters and edits.
        if self.stride >= 8 && !overlay {
            (workers / 2).clamp(1, 12)
        } else if self.stride == 1 && workers >= 16 && !overlay && budget != Budget::MiB32 {
            // Fill a cold viewport faster while leaving at least half the pool
            // free. The extra readers are transient. Keep the smaller limit
            // for low-memory profiles and overlays with per-tile values.
            8
        } else if self.stride == 1 && workers >= 8 {
            // A view centered on a region corner needs all four neighbors.
            // Submit them together when half the pool can still run other jobs.
            4
        } else {
            workers.clamp(1, 3)
        }
    }
    fn pixels(self) -> usize {
        PIXELS / self.stride / self.stride
    }
}

/// Recheck the bounds between regions while panning. A new world, render
/// mode or resolution invalidates every outstanding chunk immediately.
#[derive(Default)]
pub(super) struct Demand {
    view: Option<Arc<View>>,
    generation: u64,
    active: usize,
    rows: Arc<mca_selector::tiles::PreviewRows>,
    display: mca_selector::tiles::Display,
    detail: jobs::TilePool,
}

struct View {
    stride: usize,
    bounds: std::sync::Mutex<[i32; 4]>,
    workers: jobs::TileWorkers,
}

impl View {
    fn wants(&self, Region(x, z): Region) -> bool {
        let [left, top, right, bottom] = *self.bounds.lock().unwrap();
        !self.workers.session.progress.cancelled()
            && (left..=right).contains(&x)
            && (top..=bottom).contains(&z)
    }
}

impl Demand {
    pub(super) fn cancel(&mut self) {
        if let Some(old) = self.view.take() {
            old.workers.session.progress.cancel();
            self.generation += 1;
            self.active = 0;
        }
    }

    fn request(
        &mut self,
        stride: usize,
        bounds: [i32; 4],
        display: mca_selector::tiles::Display,
    ) -> Arc<View> {
        if self.display != display {
            self.cancel();
            self.display = display;
            self.detail = Default::default();
        }
        if self.view.as_ref().is_some_and(|v| v.stride != stride) {
            self.cancel();
        }
        let current = self.view.get_or_insert_with(|| {
            Arc::new(View {
                stride,
                bounds: std::sync::Mutex::new(bounds),
                // Coarse batches can still be running when the user zooms
                // in. Keep the four detail readers available for that jump.
                workers: jobs::TileWorkers::new(
                    self.rows.clone(),
                    if stride == 1 {
                        self.detail.clone()
                    } else {
                        Default::default()
                    },
                ),
            })
        });
        *current.bounds.lock().unwrap() = bounds;
        current.clone()
    }

    // Let new work start while cancelled batches drain. Keep a hard limit
    // across repeated zoom changes even if the disk stops responding.
    fn capacity(&self, workers: usize, outstanding: usize) -> usize {
        workers
            .saturating_sub(self.active)
            .min((2 * workers).min(12).saturating_sub(outstanding))
    }

    pub(super) fn release_sources(&self) {
        self.rows.focus_sources(&[]);
    }

    #[cfg(test)]
    pub(super) fn source_usage(&self) -> (usize, usize) {
        self.rows.source_usage()
    }

    /// Discard prepared terrain, metric rows and detail readers on reload or cache clear.
    pub(super) fn clear_rows(&mut self) {
        self.cancel();
        self.rows = Arc::new(self.rows.renewed());
        self.detail = Default::default();
    }

    pub(super) fn finish(&mut self, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        self.active -= 1;
        true
    }
}

/// Reserve space for the entire viewport once, including outstanding
/// requests. Only offscreen tiles consume the remaining slots. Prefer
/// nearby terrain if a pan would put us over budget.
fn trim_offscreen<T>(
    images: &mut HashMap<Region, T>,
    [left, top, right, bottom]: [i32; 4],
    slots: usize,
) {
    if images.len() <= slots {
        return;
    }
    let visible = |r: Region| (left..=right).contains(&r.0) && (top..=bottom).contains(&r.1);
    if slots == 0 {
        images.retain(|&r, _| visible(r));
        return;
    }
    if images.keys().filter(|&&r| !visible(r)).nth(slots).is_none() {
        return;
    }
    let mut outside = Vec::new();
    for &r in images.keys().filter(|&&r| !visible(r)) {
        let dx = r.0.abs_diff(r.0.clamp(left, right));
        let dz = r.1.abs_diff(r.1.clamp(top, bottom));
        outside.push((u64::from(dx) + u64::from(dz), r));
    }
    outside.select_nth_unstable(slots);
    for &(_, region) in &outside[slots..] {
        images.remove(&region);
    }
}

impl Studio {
    pub(super) fn retained_pixels(&self) -> usize {
        self.images
            .values()
            .map(|img| PIXELS / img.stride / img.stride)
            .sum()
    }

    pub(super) fn preview_tiles(&mut self, headers: bool) -> (Vec<Tile>, Option<Coverage>) {
        let Some(w) = &self.world else {
            return (vec![], None);
        };
        let visible = if self.camera.scale < TERRAIN_SCALE {
            None
        } else {
            Some(self.visible.get(self.camera, w))
        };
        let Some(visible) = visible.filter(|v| v.len() <= MAX_TERRAIN) else {
            self.demand.cancel();
            self.ready_tiles = 0;
            let coverage = self.coverage_cache.get(
                self.camera,
                w,
                &self.selected,
                self.stroke.as_ref(),
                self.map.style.highlights(),
            );
            return (vec![], Some(coverage));
        };
        // Header masks were indexed on open. Do not queue cache reads,
        // decompression or structure scans when just showing occupancy.
        let budget = self.map.style.budget;
        let plan = if headers {
            None
        } else {
            let initial_overlay = self.map.active
                && self.scripts.map_session.is_none()
                && self.images.is_empty()
                && self.failed.is_empty();
            Plan::new(visible.len(), self.camera.scale, budget).map(|p| p.for_view(initial_overlay))
        };
        let workers = plan.map_or(0, |p| {
            // The session shares one stateful script binding. More map
            // readers would queue behind it and occupy extra Rayon workers.
            if self.scripts.map_session.is_some() {
                1
            } else {
                p.workers(rayon::current_num_threads(), self.map.active, budget)
            }
        });
        self.ready_tiles = if headers { visible.len() } else { 0 };
        let mut tiles = Vec::with_capacity(visible.len());
        let can_queue = matches!(self.cache_clear, CacheClear::Idle);
        let bounds = self.camera.region_bounds();
        let view = if let Some(p) = plan.filter(|_| can_queue) {
            Some(self.demand.request(p.stride, bounds, self.display))
        } else {
            self.demand.cancel();
            None
        };
        let generation = self.demand.generation;
        let available = self.demand.capacity(workers, self.batches);
        let mut queue = Vec::new();
        let mut extra = plan.map_or(0, |p| budget.pixels() - visible.len() * p.pixels());
        // Keep offscreen textures only while there is room for the entire
        // viewport. A replacement request leaves its coarse tile on screen.
        if let Some(p) = plan {
            let capacity = (budget.pixels() / p.pixels()).min(MAX_TERRAIN);
            let mixed = self.images.values().any(|img| img.stride != p.stride);
            let spare = if mixed { 0 } else { capacity - visible.len() };
            trim_offscreen(&mut self.images, bounds, spare);
        }
        for &(r, present) in visible {
            let mut image = None;
            if let Some(p) = plan {
                if let Some(img) = self.images.get(&r) {
                    let surplus = (PIXELS / img.stride / img.stride).saturating_sub(p.pixels());
                    if surplus <= extra {
                        extra -= surplus;
                        self.ready_tiles += usize::from(img.stride == p.stride);
                        image = Some(img.image.clone());
                    } else {
                        self.images.remove(&r);
                    }
                }
                if can_queue
                    && queue.len() < available * p.batch
                    && self.images.get(&r).is_none_or(|img| img.stride != p.stride)
                    && !self.failed.contains(&r)
                    && self.pending.insert((generation, r))
                {
                    queue.push(r);
                }
            }
            let mask = self.selected.mask(r);
            // Drawing always starts from the committed selection. A filter
            // preview may be incomplete or disappear after cancellation.
            let preview = self
                .scan
                .as_ref()
                .filter(|_| self.stroke.is_none() && self.drag.is_none())
                .and_then(|s| s.progress.preview_mask(r, mask));
            tiles.push(Tile {
                region: r,
                present,
                selected: preview
                    .unwrap_or_else(|| self.stroke.as_ref().map_or(mask, |s| s.preview(r, mask))),
                provisional: preview.is_some(),
                image,
            });
        }
        if let Some((p, view)) = plan.zip(view) {
            // Visible regions are ordered by camera distance. Reserve only
            // the nearest sources before parallel workers race to draw them.
            if p.stride < 8 && !queue.is_empty() {
                let count = self.processing.active.loaded_files().min(visible.len());
                self.demand.rows.focus_sources(&visible[..count]);
            }
            // A single batch can finish on the CPU before device startup.
            // Large views keep rendering while wgpu initializes in parallel.
            if p.stride == 1
                && self.map.active
                && !self.map.overlay.smooth
                && visible.len() > workers
                && !queue.is_empty()
            {
                mca_selector::gpu::warm_overlay_pipeline();
            }
            for group in queue.chunks(p.batch) {
                let (tx, world, overlay, display, regions) = (
                    self.tx.clone(),
                    w.clone(),
                    self.map.current(),
                    self.display,
                    group.to_vec(),
                );
                let view = view.clone();
                self.batches += 1;
                self.demand.active += 1;
                rayon::spawn(move || {
                    let rendered = view.workers.render_batch(
                        &world,
                        &regions,
                        overlay,
                        display,
                        p.stride,
                        |r| view.wants(r),
                    );
                    let _ = tx.try_send(Message::Tiles {
                        generation,
                        requested: regions,
                        rendered,
                    });
                });
            }
        }
        (tiles, None)
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, MAX_TERRAIN, Plan};
    #[test]
    fn batches_follow_the_latest_bounds_resolution_and_world() {
        use super::{Demand, Region};
        let mut demand = Demand::default();
        let distant = demand.request(16, [-1, -2, 2, 0], Default::default());
        let first = Region(-1, -2);
        let last = Region(2, 0);
        assert!(distant.wants(first) && distant.wants(last));
        assert!(!distant.wants(Region(3, 0)));
        let bounds = [0, 0, 4, 4];
        demand.request(16, bounds, Default::default());
        assert!(!distant.wants(first) && distant.wants(last));
        let detail = demand.request(1, bounds, Default::default());
        assert!(distant.workers.session.progress.cancelled() && !distant.wants(last));
        assert!(detail.wants(last));
        assert!(std::sync::Arc::ptr_eq(
            &distant.workers.session.rows,
            &detail.workers.session.rows
        ));
        demand.clear_rows();
        let next = demand.request(1, bounds, Default::default());
        assert!(detail.workers.session.progress.cancelled() && !detail.wants(last));
        assert!(next.wants(last));
        assert!(!std::sync::Arc::ptr_eq(
            &detail.workers.session.rows,
            &next.workers.session.rows
        ));
        demand.cancel();
        assert!(!next.wants(last));
        // Zooming back must not revive a previous request.
        assert!(demand.request(16, bounds, Default::default()).wants(last));
        assert!(distant.workers.session.progress.cancelled());
    }
    #[test]
    fn detail_readers_survive_zoom_but_not_a_different_display_or_world() {
        let mut demand = super::Demand::default();
        let bounds = [0, 0, 1, 1];
        let surface = mca_selector::tiles::Display::default();
        let first = demand.request(1, bounds, surface);
        let overview = demand.request(16, bounds, surface);
        assert!(!first.workers.shares_readers(&overview.workers));
        demand.cancel();
        let second = demand.request(1, bounds, surface);
        assert!(first.workers.shares_readers(&second.workers));
        assert!(first.workers.session.progress.cancelled());
        assert!(overview.workers.session.progress.cancelled());
        assert!(!second.workers.session.progress.cancelled());
        let changed = mca_selector::tiles::Display {
            shading: !surface.shading,
            ..surface
        };
        let other = demand.request(1, bounds, changed);
        assert!(!second.workers.shares_readers(&other.workers));
        assert!(second.workers.session.progress.cancelled());
        demand.clear_rows();
        let reload = demand.request(1, bounds, changed);
        assert!(!other.workers.shares_readers(&reload.workers));
        assert!(other.workers.session.progress.cancelled());
    }

    #[test]
    fn late_batches_cannot_release_current_work_or_exceed_the_limit() {
        let mut demand = super::Demand::default();
        let bounds = [-1, -1, 1, 1];
        demand.request(16, bounds, Default::default());
        let old = demand.generation;
        demand.active = 3;
        assert_eq!(demand.capacity(3, 3), 0);
        demand.request(1, bounds, Default::default());
        assert_eq!(demand.capacity(4, 3), 4);
        let current = demand.generation;
        demand.active = 4;
        assert!(!demand.finish(old));
        assert_eq!(demand.active, 4);
        assert!(demand.finish(current));
        assert_eq!(demand.capacity(4, 5), 1);
        demand.cancel();
        assert!(!demand.finish(current));
        assert_eq!(demand.active, 0);
        for workers in 1..=12 {
            for in_flight in 0..=12 {
                assert!(demand.capacity(workers, in_flight) <= workers);
                assert!(demand.capacity(workers, in_flight) + in_flight <= 12);
            }
        }
    }

    #[gpui::test]
    fn a_late_error_from_the_same_region_does_not_poison_the_new_view(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::*;
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        view.update(cx, |s, cx| {
            let r = Region(0, 0);
            let bounds = [-1, -1, 0, 0];
            s.demand.request(16, bounds, Default::default());
            let old = s.demand.generation;
            s.pending.insert((old, r));
            s.demand.active = 1;
            s.demand.request(1, bounds, Default::default());
            let current = s.demand.generation;
            s.pending.insert((current, r));
            s.demand.active = 1;
            s.batches = 2;
            s.inbox.push_back(Message::Tiles {
                generation: old,
                requested: vec![r],
                rendered: vec![(r, Err(anyhow::anyhow!("old render")))],
            });
            s.poll(cx);
            assert!(!s.error && s.failed.is_empty());
            assert_eq!(s.batches, 1);
            assert_eq!(s.pending, HashSet::from([(current, r)]));
            s.inbox.push_back(Message::Tiles {
                generation: current,
                requested: vec![r],
                rendered: vec![(r, Err(anyhow::anyhow!("current render")))],
            });
            s.poll(cx);
            assert!(s.error && s.status.contains("current render"));
            assert_eq!(s.failed, HashSet::from([r]));
            assert!(s.pending.is_empty());
            assert_eq!(s.batches, 0);
            assert_eq!(s.demand.active, 0);
        });
    }

    #[test]
    fn keep_visible_and_nearby_tiles_until_the_limit() {
        use super::{Region, trim_offscreen};
        use std::collections::HashMap;

        let mut images: HashMap<_, _> = (-6..=6).map(|x| (Region(x, 0), ())).collect();
        trim_offscreen(&mut images, [-2, 0, 2, 0], 4);
        assert_eq!(images.len(), 9);
        for x in -4..=4 {
            assert!(images.contains_key(&Region(x, 0)));
        }
        trim_offscreen(&mut images, [0, 0, 4, 0], 4);
        assert_eq!(images.len(), 9);
        trim_offscreen(&mut images, [1, 0, 4, 0], 0);
        assert_eq!(images.len(), 4);
        trim_offscreen(&mut images, [5, 5, 7, 7], 0);
        assert!(images.is_empty());
    }

    #[test]
    fn reserve_for_pending_tiles_without_evicting_overlapping_views() {
        use super::{Region, trim_offscreen};
        use std::collections::HashMap;
        for budget in Budget::ALL {
            let mut images = HashMap::new();
            for center in (-3..=3).chain((-3..3).rev()) {
                let bounds = [center - 3, -2, center + 2, 1];
                trim_offscreen(&mut images, bounds, budget as usize - 24);
                for x in bounds[0]..=bounds[2] {
                    for z in bounds[1]..=bounds[3] {
                        images.insert(Region(x, z), ());
                    }
                }
                assert!(images.len() <= budget as usize);
            }
            assert_eq!(images.len(), (budget as usize).min(48));
        }
    }

    #[test]
    fn only_the_first_large_overlay_batch_uses_single_regions() {
        for budget in Budget::ALL {
            let large = Plan::new(2116, 0.4, budget).unwrap();
            assert_eq!(large.for_view(true).batch, 1);
            assert_eq!(large.for_view(false).batch, 16);
            assert_eq!(large.for_view(true).stride, large.stride);
            let smaller = Plan::new(2048, 0.4, budget).unwrap();
            assert_eq!(smaller.for_view(true).batch, smaller.batch);
        }
    }

    #[test]
    fn parallel_detail_reserves_workers_for_other_jobs() {
        let detail = Plan::new(4, 16., Budget::MiB32).unwrap();
        let coarse = Plan::new(4096, 0.25, Budget::MiB32).unwrap();
        for n in 1..=32 {
            for overlay in [false, true] {
                assert_eq!(
                    detail.workers(n, overlay, Budget::MiB32),
                    if n >= 8 { 4 } else { n.min(3) }
                );
            }
            assert_eq!(coarse.workers(n, true, Budget::MiB32), n.min(3));
        }
    }

    #[test]
    fn extra_detail_readers_require_headroom_and_plain_terrain() {
        for budget in [Budget::MiB64, Budget::MiB128, Budget::MiB256] {
            let detail = Plan::new(24, 6., budget).unwrap();
            for n in [8, 12, 15, 16, 24, 32, 128] {
                assert_eq!(detail.workers(n, true, budget), 4);
                let workers = detail.workers(n, false, budget);
                assert_eq!(workers, if n >= 16 { 8 } else { 4 });
                assert!(workers * 2 <= n);
            }
        }
    }

    #[test]
    fn bound_texture_residency() {
        for budget in Budget::ALL {
            for n in 1..=MAX_TERRAIN {
                for scale in [0.25, 0.4, 0.67, 1., 2., 4., 6., 10., 160.] {
                    let p = Plan::new(n, scale, budget).unwrap();
                    assert!(p.pixels() * n <= budget.pixels());
                    assert!(p.stride <= 16 && p.stride.is_power_of_two());
                    assert!(p.batch <= 16);
                    assert_eq!(p.workers(1, false, budget), 1);
                    assert!(p.workers(32, true, budget) <= if p.stride == 1 { 4 } else { 3 });
                    assert!(p.workers(32, false, budget) <= 12);
                    assert!(p.pixels() * p.batch <= super::PIXELS);
                }
            }
            assert_eq!(Plan::new(1024, 0.67, budget).unwrap().stride, 16);
            assert!(Plan::new(MAX_TERRAIN + 1, 0.4, budget).is_none());
        }
    }
}
