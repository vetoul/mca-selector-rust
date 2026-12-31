//! Placement reads in-memory region masks only. Keep one large count in
//! flight and ignore its result if the map, source, clip or offset changes.
use super::*;
use mca_selector::relocate::ImportCounts;

#[derive(Clone)]
struct Inputs {
    world: Arc<World>,
    chunks: Arc<Selection>,
    limit: Option<Arc<Selection>>,
    offset: (i32, i32),
}

impl Inputs {
    fn read(s: &Studio) -> Option<Self> {
        Some(Self {
            offset: s.tools.offset?,
            world: s.world.clone()?,
            chunks: s.tools.clipboard.as_ref()?.chunks.clone(),
            limit: s.tools.limit.then(|| s.selected.clone()),
        })
    }

    fn matches(&self, other: &Self) -> bool {
        self.offset == other.offset
            && Arc::ptr_eq(&self.world, &other.world)
            && Arc::ptr_eq(&self.chunks, &other.chunks)
            && match (&self.limit, &other.limit) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
    }

    fn count(&self) -> anyhow::Result<ImportCounts> {
        ImportCounts::copied(
            &self.world,
            &self.chunks,
            self.offset,
            self.limit.as_deref(),
        )
    }
}

pub(super) struct Preview {
    inputs: Inputs,
    pub(super) result: Option<anyhow::Result<ImportCounts>>,
}

impl Studio {
    pub(super) fn nudge_placement(&mut self, dx: i32, dz: i32) {
        let Some((x, z)) = self.tools.offset else {
            return;
        };
        let next = (x.saturating_add(dx), z.saturating_add(dz));
        // A held drag measures from its grab point. Move that point by the
        // applied delta so the next mouse move keeps the keyboard adjustment.
        if let Some((a, b)) = &mut self.grab {
            *a += i64::from(x) - i64::from(next.0);
            *b += i64::from(z) - i64::from(next.1);
        }
        self.tools.offset = Some(next);
    }

    pub(super) fn refresh_placement(&mut self) {
        if self.placement.as_ref().is_some_and(|p| p.result.is_none()) {
            return;
        }
        let Some(inputs) = Inputs::read(self) else {
            self.placement = None;
            return;
        };
        if self
            .placement
            .as_ref()
            .is_some_and(|p| p.inputs.matches(&inputs))
        {
            return;
        }
        let result = if inputs.chunks.regions.len() <= 64 {
            Some(inputs.count())
        } else {
            let task = inputs.clone();
            let tx = self.tx.clone();
            rayon::spawn(move || {
                let _ = tx.try_send(Message::Placement(task.count()));
            });
            None
        };
        self.placement = Some(Preview { inputs, result });
    }

    pub(super) fn placement_counts(&self) -> Option<&anyhow::Result<ImportCounts>> {
        let preview = self.placement.as_ref()?;
        if !preview.inputs.matches(&Inputs::read(self)?) {
            return None;
        }
        // Counts can change on release. A placement outside the build
        // limits is invalid even if the user excludes the offending chunk.
        let result = preview.result.as_ref()?;
        if result.is_ok() && self.tools.limit && self.removing_destinations() {
            return None;
        }
        Some(result)
    }

    pub(super) fn paste_preview(&self) -> Option<viewport::Paste> {
        use mca_selector::selection::{ChunkRect, Mask};
        let offset = self.tools.offset?;
        let chunks = &self.tools.clipboard.as_ref()?.chunks;
        let world = self.world.as_ref()?;
        let outside = self.placement_counts().is_some_and(Result::is_err);
        let removing = self.drag.map(|drag| {
            let (x, z, a, b) = drag.bounds();
            ChunkRect::new(x, z, a, b)
        });
        Some(viewport::Paste::new(
            self.camera,
            chunks,
            offset,
            |region| {
                if outside {
                    return Mask::default();
                }
                let mut allowed = Mask::FULL;
                if self.tools.limit {
                    allowed = self.selected.mask(region);
                    if let Some(brush) = &self.stroke {
                        allowed = brush.preview(region, allowed);
                    } else if let Some(rect) = removing {
                        allowed = allowed.intersect(rect.mask(region).inverted());
                    }
                }
                if !self.tools.overwrite
                    && let Some(present) = world.regions.get(&region)
                {
                    allowed = allowed.intersect(present.inverted());
                }
                allowed
            },
        ))
    }

    pub(super) fn can_import(&self) -> bool {
        !self.busy
            && self.offset_draft.is_none()
            && self.writing.is_none()
            && !self.removing_destinations()
            && matches!(self.placement_counts(), Some(Ok(n)) if n.affected(self.tools.overwrite) > 0)
    }
}

#[cfg(test)]
#[gpui::test]
fn clearing_the_destination_never_widens_a_limited_paste(cx: &mut gpui::TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("world");
    mca_selector::fixture::generate(&folder, 1, false).unwrap();
    let world = Arc::new(World::open(&folder).unwrap());
    let mut source = Selection::default();
    source.set(0, 0, true);
    source.set(1, 0, true);
    let (view, cx) = cx.add_window_view(|win, cx| {
        let mut s = Studio::empty(None, win, cx);
        s.tools.clipboard = Some(jobs::Clipboard::copy(world.clone(), &source).unwrap());
        s.world = Some(world);
        s.pending.insert((s.epoch, Region(0, 0)));
        let mut destination = Selection::default();
        destination.set(0, 0, true);
        s.change(destination);
        s.place_at((0, 0));
        s.tools.overwrite = true;
        s
    });
    let check = |cx: &mut VisualTestContext, limited, empty, occupied| {
        view.update(cx, |s, _| {
            s.refresh_placement();
            let counts = s.placement_counts().unwrap().as_ref().unwrap();
            assert_eq!(s.tools.limit, limited);
            assert_eq!((counts.empty, counts.occupied), (empty, occupied));
            assert_eq!(s.can_import(), empty + occupied > 0);
            assert!(!s.busy && s.writing.is_none());
        });
    };
    let toggle = |cx: &mut VisualTestContext| {
        view.update_in(cx, |s, win, cx| s.act(Action::LimitPaste, win, cx));
    };
    toggle(cx);
    check(cx, true, 0, 1);
    cx.simulate_keystrokes("ctrl-l");
    check(cx, true, 0, 0);
    cx.simulate_keystrokes("ctrl-v ctrl-z");
    check(cx, true, 0, 1);
    cx.simulate_keystrokes("ctrl-y");
    check(cx, true, 0, 0);
    toggle(cx);
    check(cx, false, 0, 2);
    toggle(cx);
    check(cx, true, 0, 0);

    // A destination mask can include only chunks outside the generated terrain.
    view.update(cx, |s, _| {
        let mut empty = Selection::default();
        empty.set(32, 0, true);
        s.change(empty);
        s.nudge_placement(32, 0);
        s.camera.x = 32.5;
        s.camera.z = 0.5;
        assert_eq!(s.count, 0);
        assert!(!s.include_empty);
    });
    check(cx, true, 1, 0);
    let at = view.read_with(cx, |s, _| s.bounds.get().center());
    for shift in [false, true] {
        let modifiers = Modifiers {
            shift,
            ..Default::default()
        };
        cx.simulate_mouse_down(at, MouseButton::Right, modifiers);
        cx.simulate_mouse_up(at, MouseButton::Right, modifiers);
        check(cx, true, 0, 0);
        cx.simulate_keystrokes("ctrl-z");
        check(cx, true, 1, 0);
    }
    toggle(cx);
    check(cx, false, 2, 0);
    toggle(cx);
    check(cx, true, 1, 0);
    cx.simulate_keystrokes("ctrl-l escape");
    view.update(cx, |s, _| {
        assert!(s.tools.offset.is_none());
        s.place_at((32, 0));
    });
    check(cx, false, 2, 0);
}

#[cfg(test)]
#[path = "paste_targets_tests.rs"]
mod paste_targets_tests;

#[cfg(test)]
#[gpui::test]
fn placement_takes_over_unfinished_map_gestures(cx: &mut gpui::TestAppContext) {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("world");
    mca_selector::fixture::generate(&folder, 1, false).unwrap();
    let world = Arc::new(World::open(&folder).unwrap());
    let mut source = Selection::default();
    source.set(16, 16, true);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let mut s = Studio::empty(None, window, cx);
        s.tools.clipboard = Some(jobs::Clipboard::copy(world.clone(), &source).unwrap());
        s.world = Some(world);
        s.pending.insert((s.epoch, Region(0, 0)));
        s.camera.x = 16.5;
        s.camera.z = 16.5;
        s.camera.scale = 12.;
        s
    });
    let a = view.read_with(cx, |s, _| s.bounds.get().center());
    let b = a + point(px(36.), px(-12.));
    let left = MouseButton::Left;
    for brush in [false, true] {
        let modifiers = Modifiers {
            shift: brush,
            ..Default::default()
        };
        cx.simulate_mouse_down(a, left, modifiers);
        cx.simulate_mouse_move(b, left, modifiers);
        view.read_with(cx, |s, _| {
            assert_eq!(s.stroke.is_some(), brush);
            assert_eq!(s.drag.is_some(), !brush);
        });
        cx.simulate_keystrokes("ctrl-v");
        cx.simulate_mouse_up(b, left, Default::default());
        view.read_with(cx, |s, _| {
            assert_eq!(s.tools.offset, Some((0, 0)));
            assert_eq!(s.count, 0);
            assert!(s.undo.is_empty());
        });
        cx.simulate_keystrokes("b");
        cx.simulate_mouse_down(a, left, modifiers);
        cx.simulate_mouse_move(b, left, modifiers);
        view.update(cx, |s, _| {
            assert_eq!(s.tools.offset, Some((3, -1)));
            assert!(s.grab.is_some());
            assert!(!s.extend_pointer(s.hover.unwrap().chunk));
        });
        cx.simulate_keystrokes("right down");
        cx.simulate_mouse_move(a, left, modifiers);
        cx.simulate_mouse_up(a, left, modifiers);
        view.read_with(cx, |s, _| {
            assert_eq!(s.tools.offset, Some((1, 1)));
            assert!(s.pointer == PointerMode::Select);
            assert!(s.undo.is_empty());
        });
        cx.simulate_keystrokes("escape");
    }
    cx.simulate_click(a, Default::default());
    view.read_with(cx, |s, _| {
        assert_eq!(s.count, 1);
        assert_eq!(s.undo.len(), 1);
    });
}

#[cfg(all(windows, test))]
#[test]
#[ignore = "requires a native GPUI window and the background executor"]
fn placement_ignores_superseded_counts() -> anyhow::Result<()> {
    use anyhow::ensure;
    use mca_selector::selection::Mask;
    use std::time::{Duration, Instant};

    compact_layout::compact_async(None, async |cx, handle, _| {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Destination");
        mca_selector::fixture::generate(&folder, 1, false)?;
        let dst = Arc::new(World::open(&folder)?);
        // The source has a large in-memory index only. Counting must not read its files.
        let mut src = World::open(&folder)?;
        for x in 0..64 {
            for z in 0..64 {
                src.regions.insert(Region(x, z), Mask::FULL);
            }
        }
        src.count = 4_194_304;
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        let clip = jobs::Clipboard::copy(Arc::new(src), &all)?;
        let mut selected = Selection::default();
        selected.set(0, 0, true);
        selected.set(1, 1, true);
        cx.update_window(handle, |root, window, cx| {
            let studio = root.downcast::<Studio>().unwrap();
            studio.update(cx, |s, cx| {
                s.accept_index(dst);
                s.apply(Arc::new(selected));
                s.tools.clipboard = Some(clip);
                s.place_at((0, 0));
                s.refresh_placement();
                assert!(s.placement.as_ref().unwrap().result.is_none());
                for _ in 0..12 {
                    s.act(Action::Move(1, 0), window, cx);
                    s.refresh_placement();
                }
                s.act(Action::EditOffset, window, cx);
                s.replace_text_in_range(None, "1", window, cx);
                s.act(Action::CloseOffset(true), window, cx);
                assert_eq!(s.tools.offset, Some((1, 0)));
                // The old count still owns the single background slot.
                assert_eq!(s.placement.as_ref().unwrap().inputs.offset, (0, 0));
                assert!(s.placement_counts().is_none());
                s.act(Action::LimitPaste, window, cx);
                assert!(!s.can_import());
            });
        })?;
        let start = Instant::now();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(10))
                .await;
            let ready =
                cx.update_window(handle, |root, window, cx| -> anyhow::Result<bool> {
                    window.draw(cx).clear(cx);
                    let studio = root.downcast::<Studio>().unwrap();
                    let s = studio.read(cx);
                    let Some(result) = s.placement_counts() else {
                        return Ok(false);
                    };
                    let counts = result.as_ref().unwrap();
                    ensure!(counts.empty == 0 && counts.occupied == 1);
                    ensure!(!s.can_import() && !s.busy);
                    studio.update(cx, |s, cx| {
                        s.act(Action::Overwrite, window, cx);
                        assert!(s.can_import());
                        s.act(Action::Move(1, 0), window, cx);
                        assert!(!s.can_import());
                        s.refresh_placement();
                        s.act(Action::CancelPaste, window, cx);
                        assert!(!s.can_import());
                    });
                    Ok(true)
                })??;
            if ready {
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(10),
                "Placement count timed out"
            );
        }
        Ok(())
    })
}

#[cfg(all(windows, test))]
#[test]
#[ignore = "benchmarks GPUI draw time for a large placement, requires a Windows GPU"]
fn drag_large_placement() -> anyhow::Result<()> {
    compact_layout::compact_async("MCA_SELECTOR_DRAG_FRAMES", async |cx, handle, output| {
        for sparse in [false, true] {
            measure_drag(cx, handle, output.as_deref(), sparse)?;
        }
        Ok(())
    })
}

#[cfg(all(windows, test))]
fn measure_drag(
    cx: &mut AsyncApp,
    handle: AnyWindowHandle,
    output: Option<&std::path::Path>,
    sparse: bool,
) -> anyhow::Result<()> {
    use mca_selector::selection::Mask;
    use std::time::Instant;
    let temp = tempfile::tempdir()?;
    let folder = temp.path().join("Test");
    mca_selector::fixture::generate(&folder, 1, false)?;
    let world = Arc::new(World::open(&folder)?);
    let mut src = World::open(&folder)?;
    // Populate the same number of regions in both layouts. Empty rows and
    // columns between isolated regions prevent adjacent-quad batching.

    let step = if sparse { 2 } else { 1 };
    let mut mask = Mask::default();
    mask.0[0] = u64::MAX;
    for x in -128..128 {
        for z in -128..128 {
            src.regions.insert(Region(x * step, z * step), mask);
        }
    }
    src.count = 4_194_304;
    let all = Selection {
        inverted: true,
        ..Default::default()
    };
    let clip = jobs::Clipboard::copy(Arc::new(src), &all)?;
    assert_eq!(clip.count, 4_194_304);
    cx.update_window(handle, |root, window, cx| -> anyhow::Result<()> {
        let studio = root.downcast::<Studio>().unwrap();
        studio.update(cx, |s, _| {
            s.accept_index(world);
            s.tools.clipboard = Some(clip);
            s.place_at((0, 0));
            s.camera.x = 0.;
            s.camera.z = 0.;
        });
        let zooms = if sparse {
            [
                ("sparse-overlap", 0.03125),
                ("isolated", 0.0625),
                ("fractional", 0.071),
            ]
        } else {
            [("overlap", 0.0625), ("adjacent", 0.125), ("detail", 0.5)]
        };
        for (name, scale) in zooms {
            let mut draw = |reference: bool| -> anyhow::Result<_> {
                studio.read(cx).mask_cache.borrow_mut().reference_paste = reference;
                let mut samples = Vec::new();
                for i in -7..=7 {
                studio.update(cx, |s, _| {
                    s.camera.scale = scale;
                    s.tools.offset = Some((i * 16, i * 8));
                });
                let start = Instant::now();
                window.draw(cx).clear(cx);
                if i >= -5 {
                    samples.push(start.elapsed());
                }
            }
            samples.sort_unstable();
            println!(
                "4,194,304 chunks / 65,536 regions {name}{} median {:?}, slowest {:?}, {} quads",
                if reference { " reference" } else { "" }, samples[6], samples[12], window.painted_quads().len()
            );
            window.render_to_image()
            };
            let actual = draw(false)?;
            if let Some(dir) = output {
                actual.save(dir.join(format!("{name}.png")))?;
            }
            if sparse {
                // Rerender the same frame using individual GPUI rectangles.
                // A single 8-bit rounding step can differ at blended edges.
                let reference = draw(true)?;
                assert_eq!(reference.dimensions(), actual.dimensions());
                let error = actual
                    .as_raw()
                    .iter()
                    .zip(reference.as_raw())
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                assert!(error <= 1, "{name} maximum channel error {error}");
            }
        }
        studio.read(cx).mask_cache.borrow_mut().reference_paste = false;
        Ok(())
    })??;
    Ok(())
}
