//! Choose how many source blocks each preview pixel covers. A 512-square
//! tile costs a MiB of raw pixels. Keep up to 64 MiB, using extra headroom
//! at distant scales to retain closer tiles during zoom transitions.
use super::*;

pub(super) const MAX_TERRAIN: usize = 2048;
pub(super) const MAX_DETAIL: usize = 64;
const WORKERS: usize = 3;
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
            batch: stride.min(8),
        })
    }
    fn pixels(self) -> usize {
        PIXELS / self.stride / self.stride
    }
}

impl Studio {
    pub(super) fn preview_tiles(&mut self, win: &mut Window) -> Vec<Tile> {
        let Some(w) = &self.world else {
            return vec![];
        };
        let visible = self.visible.get(self.camera, w);
        let plan = Plan::new(visible.len(), self.camera.scale);
        self.ready_tiles = 0;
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
                let keep: HashSet<_> = visible.iter().map(|&(r, _)| r).collect();
                self.images.retain(|r, img| {
                    if keep.contains(r) {
                        true
                    } else {
                        let _ = win.drop_image(img.image.clone());
                        false
                    }
                });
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
                    } else if let Some(old) = self.images.remove(&r) {
                        let _ = win.drop_image(old.image);
                    }
                }
                if can_queue
                    && self.batches < WORKERS
                    && queue.len() < (WORKERS - self.batches) * p.batch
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
            for group in queue.chunks(p.batch) {
                let (tx, root, epoch, overlay, display, regions) = (
                    self.tx.clone(),
                    w.root.clone(),
                    self.epoch,
                    self.map.current(),
                    self.display,
                    group.to_vec(),
                );
                self.batches += 1;
                rayon::spawn(move || {
                    let result = jobs::render_batch(&root, &regions, overlay, display, p.stride);
                    let _ = tx.send(Message::Tiles(epoch, result));
                });
            }
        }
        tiles
    }
}

#[cfg(test)]
mod tests {
    use super::{BUDGET, MAX_TERRAIN, Plan};
    #[test]
    fn bound_texture_residency() {
        for n in 1..=MAX_TERRAIN {
            for scale in [0.4, 0.67, 1., 2., 4., 6., 10., 160.] {
                let p = Plan::new(n, scale).unwrap();
                assert!(p.pixels() * n <= BUDGET);
                assert!(p.stride <= 16 && p.stride.is_power_of_two());
                assert!(p.batch <= 8);
            }
        }
        assert_eq!(Plan::new(1024, 0.67).unwrap().stride, 16);
        assert!(Plan::new(MAX_TERRAIN + 1, 0.4).is_none());
    }
}
