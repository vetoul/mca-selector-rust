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
            self.markers.retain(|r, _| !target.contains(*r));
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
            stamp: Some(Arc::from("r1")),
            stride: 1,
            unreadable: None,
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
            s.scanning.insert((s.epoch, r), s.images[&r].image.id);
            // A structures-only scan failed to open the file. The user
            // switched layers before the worker's reply reached the UI.
            let result = mca_selector::structures::MarkerPreview::read(temp.path(), r, true, false);
            s.map.structures = false;
            s.map.banners = true;
            s.inbox.push_back(Message::Markers(s.epoch, r, result));
            s.poll(cx);
            assert!(s.error && s.scanning.is_empty());
            let layers = &s.markers.peek(&r).unwrap().layers;
            assert!(layers.banners.is_none(), "banners still need a scan");
            assert!(layers.starts.as_ref().unwrap().is_empty());
            s.redraw_tiles();
            assert!(!s.markers.contains_key(&r));
        });
    }

    #[gpui::test]
    fn overlay_and_height_changes_reuse_completed_marker_scans(cx: &mut gpui::TestAppContext) {
        use mca_selector::selection::Mask;
        use mca_selector::structures::{MapMarkers, MarkerPreview};
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        let temp = tempfile::tempdir().unwrap();
        view.update(cx, |s, cx| {
            // Model a full detail viewport. Only the first region has a hit.
            // All the other completed reads must survive changes too.
            let mut scene = s.scene();
            scene.header_color = None;
            let mut world = sparse_world();
            world.layers = mca_selector::world::Layers::standard(temp.path());
            world.regions.clear();
            s.map.structures = true;
            s.map.banners = true;
            let first = Region(0, 0);
            for i in 0..MAX_DETAIL {
                let r = Region((i % 8) as i32, (i / 8) as i32);
                world.regions.insert(r, Mask::FULL);
                s.images.insert(r, image());
                scene.tiles.push(viewport::Tile {
                    region: r,
                    present: Mask::FULL,
                    selected: Mask::default(),
                    provisional: false,
                    image: None,
                });
                let mut starts = mca_selector::structures::Markers::new();
                if r == first {
                    starts.insert(0, vec!["minecraft:fortress".into()]);
                }
                let layers = MapMarkers {
                    starts: Some(starts),
                    banners: Some(Default::default()),
                };
                s.scanning.insert((s.epoch, r), s.images[&r].image.id);
                s.inbox.push_back(Message::Markers(
                    s.epoch,
                    r,
                    MarkerPreview {
                        layers,
                        warning: None,
                    },
                ));
            }
            world.count = MAX_DETAIL as u64 * 1024;
            s.world = Some(Arc::new(world));
            s.poll(cx);
            for step in 0..3 {
                let epoch = s.epoch;
                match step {
                    0 => s.control(Control::Apply),
                    1 => s.control(Control::Shading),
                    _ => s.set_view(VerticalView::Below(32)),
                }
                assert_eq!(s.epoch, epoch + 1);
                assert!(s.images.is_empty());
                for tile in &scene.tiles {
                    s.accept_image(tile.region, image());
                }
                s.marker_layer(&mut scene);
                assert!(s.scanning.is_empty(), "unexpected scan after step {step}");
                assert!(s.hovered_markers(first, 0, None).contains("fortress"));
            }
            let epoch = s.epoch;
            s.scanning.insert((epoch, first), s.images[&first].image.id);
            s.control(Control::Refresh);
            s.images.insert(first, image());
            s.finish_markers(
                epoch,
                first,
                MarkerPreview {
                    layers: MapMarkers {
                        starts: Some(Default::default()),
                        banners: None,
                    },
                    warning: None,
                },
            );
            assert!(s.markers.is_empty() && s.scanning.is_empty());
        });
    }

    #[gpui::test]
    fn banner_cache_tracks_external_chunk_replacements(cx: &mut gpui::TestAppContext) {
        use mca_selector::{region::Writer, structures::MarkerPreview};
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("region");
        std::fs::create_dir(&dir).unwrap();
        let r = Region(0, 0);
        let banner = |name: &str| {
            let chunk = fastnbt::nbt!({"DataVersion":4325,"xPos":0,"zPos":0,"yPos":-4,
            "Status":"minecraft:full","sections":[{"Y":3i8,
                "block_states":{"palette":[{"Name":"minecraft:sand"}]},
                "biomes":{"palette":["minecraft:plains"]}}],
            "block_entities":[
                {"id":"minecraft:banner","x":2,"y":72,"z":3,"CustomName":{"text":name}}
            ]});
            std::fs::write(dir.join("c.0.0.mcc"), fastnbt::to_bytes(&chunk).unwrap()).unwrap();
        };
        banner("Old");
        let mut writer = Writer::create(&dir.join(r.name())).unwrap();
        writer.push(0, 1, &[0, 0, 0, 1, 131]).unwrap();
        writer.finish().unwrap();
        let tiles = Tiles::open(
            temp.path(),
            &temp.path().join("tiles.db"),
            Display::default(),
        )
        .unwrap();
        let render = || {
            let (tile, damage) = tiles.preview_at(r, None, 1).unwrap();
            if let Some(damage) = damage {
                panic!("{}", damage.first_error)
            }
            assert!(tile.stamp.is_some());
            jobs::Image {
                stamp: tile.stamp,
                ..image()
            }
        };
        let (view, cx) = cx.add_window_view(|window, cx| Studio::empty(None, window, cx));
        view.update(cx, |s, _| {
            s.map.banners = true;
            let original = render();
            let stamp = original.stamp.clone();
            s.accept_image(r, original);
            let read = |s: &mut Studio| {
                s.scanning.insert((s.epoch, r), s.images[&r].image.id);
                MarkerPreview::for_tile(&dir, r, false, true, s.images[&r].stamp.as_deref())
            };
            let result = read(s);
            s.finish_markers(s.epoch, r, result);
            assert!(s.hovered_markers(r, 0, None).contains("Old"));
            s.redraw_tiles();
            assert!(s.hovered_markers(r, 0, None).is_empty());
            s.accept_image(r, render());
            assert!(s.hovered_markers(r, 0, None).contains("Old"));
            let late = read(s);
            banner("New name");
            assert!(
                MarkerPreview::for_tile(&dir, r, false, true, stamp.as_deref())
                    .warning
                    .is_some()
            );
            s.accept_image(r, render());
            s.finish_markers(s.epoch, r, late);
            assert!(!s.markers.contains_key(&r));
            let result = read(s);
            s.finish_markers(s.epoch, r, result);
            assert!(s.hovered_markers(r, 0, None).contains("New name"));
            s.accept_image(
                r,
                jobs::Image {
                    stamp: None,
                    ..image()
                },
            );
            assert!(!s.markers.contains_key(&r));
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
            s.markers.insert(edge, Default::default());
            s.markers.insert(outside, Default::default());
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
            assert!(!s.markers.contains_key(&edge) && s.markers.contains_key(&outside));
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
