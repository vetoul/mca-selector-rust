//! Preview-only diagnostics. Hold one message and a fixed-size mask per
//! affected region, even if all 1,024 chunks are unreadable.
use crate::selection::{Mask, Region};

#[derive(Debug, Default)]
pub struct Unreadable {
    pub slots: Mask,
    pub first_error: String,
}

impl Unreadable {
    pub(super) fn record(&mut self, region: Region, slot: usize, error: impl std::fmt::Display) {
        // Chunks stream in sector order. Report the first failure in map order.
        if self.slots.indices().next().is_none_or(|first| slot < first) {
            let (x, z) = region.chunk(slot);
            let reason: String = error
                .to_string()
                .chars()
                .take(160)
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect();
            self.first_error = format!("{x}, {z}  /  {reason}");
        }
        self.slots.set(slot, true);
    }

    /// Draw an opaque cross after compositing any overlays. Even a single
    /// pixel per chunk at the coarsest zoom stays visibly distinct.
    pub(super) fn mark(&self, pixels: &mut [u8], stride: usize) {
        let edge = 16 / stride;
        let width = super::WIDTH / stride;
        for slot in self.slots.indices() {
            let x = (slot % 32) * edge;
            let z = (slot / 32) * edge;
            for row in 0..edge {
                for col in 0..edge {
                    let start = ((z + row) * width + x + col) * 4;
                    let color = if col == row || col + row == edge - 1 {
                        [255, 74, 99, 255]
                    } else {
                        [66, 16, 32, 255]
                    };
                    pixels[start..start + 4].copy_from_slice(&color);
                }
            }
        }
    }
}
