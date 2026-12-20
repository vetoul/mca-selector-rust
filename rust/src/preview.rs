//! Choose how many source blocks each preview pixel covers. A 512-square
//! tile costs a MiB of raw pixels. Keep up to 64 MiB, using extra headroom
//! at distant scales to retain closer tiles during zoom transitions.
use super::*;

use viewport::{Coverage, MAX_TERRAIN, TERRAIN_SCALE};
pub(super) const MAX_DETAIL: usize = 64;
const DETAIL_WORKERS: usize = 3;
const PIXELS: usize = 512 * 512;
const BUDGET: usize = PIXELS * MAX_DETAIL;

#[derive(Clone, Copy)]
struct Plan {
    stride: usize,
    batch: usize,
}
impl Plan {
    fn new(count: usize, scale: f64) -> Option<Self> {
        if count > MAX_TERRAIN {
            return None;
        }
        if count <= MAX_DETAIL {
            return Some(Self {
                stride: 1,
                batch: 1,
            });
        }
        // Cover a chunk with at least one pixel. Avoid sampling many
        // more columns than the display can resolve at this scale.
        let stride = [2, 4, 8, 16].into_iter().find(|&n| {
            PIXELS / n / n * count <= BUDGET / 2 && (n == 16 || scale * n as f64 >= 12.)
        })?;
        Some(Self {
            stride,
            batch: if count > 2048 { 16 } else { stride.min(8) },
        })
    }
    fn workers(self, workers: usize, overlay: bool) -> usize {
        // Coarse tiles have tiny upload buffers and no high-resolution atlas.
        // Leave at least half of a large Rayon pool free for filters and edits.
        if self.stride >= 8 && !overlay {
            (workers / 2).clamp(1, 12)
        } else {
            workers.clamp(1, DETAIL_WORKERS)
        }
    }
    fn pixels(self) -> usize {
        PIXELS / self.stride / self.stride
    }
}

impl Studio {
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
        let plan = if headers {
            None
        } else {
            Plan::new(visible.len(), self.camera.scale)
        };
        let workers = plan.map_or(0, |p| {
            p.workers(rayon::current_num_threads(), self.map.active)
        });
        self.ready_tiles = if headers { visible.len() } else { 0 };
        let mut tiles = Vec::with_capacity(visible.len());
        let can_queue = matches!(self.cache_clear, CacheClear::Idle);
        let mut queue = Vec::new();
        let mut extra = plan.map_or(0, |p| BUDGET - visible.len() * p.pixels());
        // Keep offscreen textures only while there is room for the entire
        // viewport. A replacement request leaves its coarse tile on screen.
        if let Some(p) = plan {
            let capacity = (BUDGET / p.pixels()).min(MAX_TERRAIN);
            let other_lod = self.images.values().any(|img| img.stride != p.stride);
            if other_lod || self.images.len() + self.pending.len() + visible.len() > capacity {
                let [left, top, right, bottom] = self.camera.region_bounds();
                self.images
                    .retain(|r, _| (left..=right).contains(&r.0) && (top..=bottom).contains(&r.1));
            }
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
                    && self.batches < workers
                    && queue.len() < (workers - self.batches) * p.batch
                    && self.images.get(&r).is_none_or(|img| img.stride != p.stride)
                    && !self.failed.contains(&r)
                    && self.pending.insert((self.epoch, r))
                {
                    queue.push(r);
                }
            }
            let mask = self.selected.mask(r);
            tiles.push(Tile {
                region: r,
                present,
                selected: self.stroke.as_ref().map_or(mask, |s| s.preview(r, mask)),
                image,
            });
        }
        if let Some(p) = plan {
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
                let (tx, world, epoch, overlay, display, regions) = (
                    self.tx.clone(),
                    w.clone(),
                    self.epoch,
                    self.map.current(),
                    self.display,
                    group.to_vec(),
                );
                self.batches += 1;
                rayon::spawn(move || {
                    let result = jobs::render_batch(&world, &regions, overlay, display, p.stride);
                    let _ = tx.try_send(Message::Tiles(epoch, result));
                });
            }
        }
        (tiles, None)
    }
}

#[cfg(test)]
mod tests {
    use super::{BUDGET, MAX_TERRAIN, Plan};
    #[test]
    fn bound_texture_residency() {
        for n in 1..=MAX_TERRAIN {
            for scale in [0.25, 0.4, 0.67, 1., 2., 4., 6., 10., 160.] {
                let p = Plan::new(n, scale).unwrap();
                assert!(p.pixels() * n <= BUDGET);
                assert!(p.stride <= 16 && p.stride.is_power_of_two());
                assert!(p.batch <= 16);
                assert_eq!(p.workers(1, false), 1);
                assert!(p.workers(32, true) <= 3);
                assert!(p.workers(32, false) <= 12);
                assert!(p.pixels() * p.batch <= super::PIXELS);
            }
        }
        assert_eq!(Plan::new(1024, 0.67).unwrap().stride, 16);
        assert!(Plan::new(MAX_TERRAIN + 1, 0.4).is_none());
    }
}
