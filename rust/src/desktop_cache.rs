//! Keep a snapshot of the requested area while outstanding renders drain.
//! Only invalidate resident images after the database transaction succeeds.
use super::*;
use mca_selector::tiles::{Tiles, cache_path};

#[derive(Clone, Copy)]
pub(super) enum Scope {
    Dimension,
    Visible,
    Selected,
}

#[derive(Clone)]
pub(super) enum Target {
    Visible([i32; 4]),
    Regions(Arc<Selection>),
}

impl Target {
    fn visible(camera: Camera) -> Self {
        Self::Visible(camera.region_bounds())
    }

    fn contains(&self, r: Region) -> bool {
        match self {
            Self::Visible([left, top, right, bottom]) => {
                (*left..=*right).contains(&r.0) && (*top..=*bottom).contains(&r.1)
            }
            Self::Regions(mask) => !mask.mask(r).is_empty(),
        }
    }

    fn evict(&self, cache: &mut Tiles) -> anyhow::Result<usize> {
        match self {
            Self::Visible(bounds) => cache.clear_visible(*bounds),
            Self::Regions(mask) => cache.clear(mask),
        }
    }
}

pub(super) enum CacheClear {
    Idle,
    Waiting(Arc<World>, Target),
    Clearing(Target),
}

impl Studio {
    pub(super) fn clear_cache(&mut self, scope: Scope) {
        if self.busy {
            return;
        }
        let Some(world) = self.world.clone() else {
            return;
        };
        let target = match scope {
            Scope::Dimension => Target::Regions(Arc::new(Selection {
                inverted: true,
                ..Selection::default()
            })),
            Scope::Visible => Target::visible(self.camera),
            Scope::Selected if self.count > 0 => Target::Regions(self.selected.clone()),
            Scope::Selected => {
                self.status = "No regions in this area".into();
                return;
            }
        };
        self.demand.cancel();
        self.cache_clear = CacheClear::Waiting(world, target);
        self.busy = true;
        self.status = "Waiting for active renders…".into();
    }

    pub(super) fn poll_cache_clear(&mut self) {
        // A prior render must not repopulate a cleared entry after commit.
        if self.pending.is_empty()
            && let CacheClear::Waiting(world, target) = &self.cache_clear
        {
            let (world, target) = (world.clone(), target.clone());
            self.cache_clear = CacheClear::Clearing(target.clone());
            self.busy = false;
            self.start("Clearing cached tiles…", move || {
                let mut cache = Tiles::open_world(&world, &cache_path()?, Display::default())?;
                Ok(Update::Cleared(target.evict(&mut cache)?))
            });
        }
    }

    pub(super) fn cache_cleared(&mut self, clear: CacheClear, count: usize) {
        if let CacheClear::Clearing(target) = clear {
            self.filter.index.clear();
            self.epoch += 1;
            self.demand.clear_rows();
            self.images.retain(|r, _| !target.contains(*r));
            self.failed.retain(|r| !target.contains(*r));
        }
        self.status = format!(
            "{}   ·   {}",
            tr("Cached tiles removed"),
            formatted(count as u64)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn image() -> jobs::Image {
        jobs::Image {
            stride: 1,
            unreadable: None,
            markers: Some(Default::default()),
            image: Arc::new(RenderImage::new([image::Frame::new(
                image::RgbaImage::new(1, 1),
            )])),
            values: Some(Box::new([42; 1024])),
        }
    }

    #[gpui::test]
    fn failed_marker_scan_only_completes_the_requested_layer(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        let temp = tempfile::tempdir().unwrap();
        view.update(cx, |s, cx| {
            let r = Region(2, -1);
            s.images.insert(r, image());
            s.scanning.insert((s.epoch, r));
            // A structures-only scan failed to open the file. The user
            // switched layers before the worker's reply reached the UI.
            let result = mca_selector::structures::MarkerPreview::read(temp.path(), r, true, false);
            s.map.structures = false;
            s.map.banners = true;
            s.inbox.push_back(Message::Markers(s.epoch, r, result));
            s.poll(cx);
            assert!(s.error && s.scanning.is_empty());
            let layers = s.images[&r].markers.as_ref().unwrap();
            assert!(layers.banners.is_none(), "banners still need a scan");
            assert!(layers.starts.as_ref().unwrap().is_empty());
        });
    }

    #[gpui::test]
    fn clearing_waits_for_renders_and_keeps_images_outside_original_view(
        cx: &mut gpui::TestAppContext,
    ) {
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        view.update(cx, |s, cx| {
            s.world = Some(Arc::new(sparse_world()));
            s.camera = Camera::default();
            let [left, top, right, bottom] = s.camera.region_bounds();
            let edge = Region(left, top);
            let outside = Region(right + 1, bottom);
            s.images.insert(edge, image());
            s.images.insert(outside, image());
            let kept = s.images[&outside].image.clone();
            s.failed
                .extend([Region(right, bottom), Region(left, top - 1)]);
            let epoch = s.epoch;
            s.pending.insert((epoch, edge));
            s.clear_cache(Scope::Visible);
            s.camera.x += 3200.;
            s.poll(cx);
            let CacheClear::Waiting(_, target) = &s.cache_clear else {
                panic!("render still pending")
            };
            assert!(s.busy);
            s.cache_clear = CacheClear::Clearing(target.clone());
            s.pending.clear();
            s.inbox.push_back(Message::Job(Ok(Update::Cleared(2))));
            s.inbox.push_back(Message::Markers(
                epoch,
                outside,
                mca_selector::structures::MarkerPreview::failed(
                    true,
                    true,
                    anyhow::anyhow!("stale"),
                ),
            ));
            s.poll(cx);
            assert!(!s.busy && !s.error && matches!(s.cache_clear, CacheClear::Idle));
            assert_eq!(s.epoch, epoch + 1);
            assert_eq!(s.images.len(), 1);
            assert!(Arc::ptr_eq(&s.images[&outside].image, &kept));
            assert_eq!(s.images[&outside].values.as_ref().unwrap()[0], 42);
            assert_eq!(s.failed, HashSet::from([Region(left, top - 1)]));
        });
    }

    #[gpui::test]
    fn clear_uses_original_selection_and_leaves_images_on_failure(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        view.update(cx, |s, cx| {
            s.world = Some(Arc::new(sparse_world()));
            s.clear_cache(Scope::Selected);
            assert!(!s.busy);
            let mut selected = Selection::default();
            selected.set(4_000_000 * 32, 10 * 32, true);
            s.apply(Arc::new(selected));
            let r = Region(4_000_000, 10);
            s.images.insert(r, image());
            s.failed.insert(Region(-4_000_000, -10));
            let epoch = s.epoch;
            s.clear_cache(Scope::Selected);
            s.apply(Arc::default());
            let CacheClear::Waiting(_, target) = &s.cache_clear else {
                panic!()
            };
            assert!(target.contains(r));
            assert!(!target.contains(Region(-4_000_000, -10)));
            s.cache_clear = CacheClear::Clearing(target.clone());
            s.inbox
                .push_back(Message::Job(Err(anyhow::anyhow!("rollback"))));
            s.poll(cx);
            assert!(s.error && !s.busy && matches!(s.cache_clear, CacheClear::Idle));
            assert_eq!(s.epoch, epoch);
            assert!(s.images.contains_key(&r));
            assert_eq!(s.failed.len(), 1);
        });
    }

    fn sparse_world() -> World {
        use mca_selector::selection::Mask;
        World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            revision: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 2048,
            regions: [
                (Region(-4_000_000, -10), Mask::FULL),
                (Region(4_000_000, 10), Mask::FULL),
            ]
            .into(),
        }
    }

    #[test]
    #[ignore = "Measures UI work before cache eviction on a sparse overview"]
    fn time_visible_clear() {
        use std::{hint::black_box, time::Instant};
        let world = sparse_world();
        let mut camera = Camera {
            width: 1000.,
            height: 720.,
            ..Default::default()
        };
        camera.fit(&world);
        let [x0, _, x1, _] = camera.region_bounds();
        assert!(x1 - x0 > 8_000_000);
        let mut times = Vec::new();
        for i in 0..8 {
            let start = Instant::now();
            // Batch snapshots as a single one can fall below the clock resolution.
            const BATCH: u128 = 16384;
            for _ in 1..BATCH {
                black_box(Target::visible(black_box(camera)));
            }
            let target = black_box(Target::visible(black_box(camera)));
            let elapsed = start.elapsed().as_nanos() / BATCH;
            for &r in world.regions.keys() {
                assert!(target.contains(r));
            }
            if i > 0 {
                times.push(elapsed);
            }
        }
        times.sort_unstable();
        eprintln!(
            "columns={} median_ns={} worst_ns={}",
            x1 - x0 + 1,
            times[3],
            times[6]
        );
    }
}
