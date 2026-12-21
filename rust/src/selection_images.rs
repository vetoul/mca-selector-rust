//! Draw a partially selected region with one small image at distant zoom.
//! Entries are shared across regions with the same mask. The image key is
//! independent of pan position, camera scale and the paste offset.
use super::{Mask, RenderImage, Window};
use gpui::{Bounds, Pixels};
use std::{collections::HashMap, sync::Arc};

const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub(super) enum Layer {
    Highlight(u32),
    Presence(u32),
}

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
struct Key {
    mask: Mask,
    layer: Layer,
    shift: u32,
}

impl Key {
    fn size(self) -> usize {
        32 >> self.shift
    }

    fn render(self) -> RenderImage {
        let side = self.size();
        // GPUI uses BGRA. Keep the hue even on transparent texels so
        // linear filtering does not darken the edge of a selection.
        let mut bgra = match self.layer {
            Layer::Highlight(color) => (color >> 8).to_le_bytes(),
            Layer::Presence(rgb) => rgb.to_le_bytes(),
        };
        let alpha = match self.layer {
            Layer::Highlight(color) => color as u8,
            Layer::Presence(_) => 255,
        };
        let mut data = image::RgbaImage::from_pixel(side as u32, side as u32, image::Rgba(bgra));
        if self.shift != 0 {
            // Below one pixel per chunk, retain coverage without aliasing
            // out isolated chunks. Aggregate a 2x2 or 4x4 cell of chunks.
            for i in self.mask.indices() {
                let pixel = ((i >> (5 + self.shift)) * side) + ((i % 32) >> self.shift);
                data.as_mut()[4 * pixel + 3] += alpha >> (2 * self.shift);
            }
        } else {
            bgra[3] = alpha;
            for i in self.mask.indices() {
                data.as_mut()[4 * i..4 * i + 4].copy_from_slice(&bgra);
            }
        }
        RenderImage::new([image::Frame::new(data)])
    }
}

struct Entry {
    image: Arc<RenderImage>,
    used: bool,
}

#[derive(Default)]
pub struct MaskCache {
    pub(super) paste: super::paste_overview::Overview,
    #[cfg(all(windows, test))]
    pub(crate) reference_paste: bool,
    entries: HashMap<Key, Entry>,
    bytes: usize,
}

impl MaskCache {
    fn texture(&mut self, key: Key) -> Option<Arc<RenderImage>> {
        let size = 4 * key.size().pow(2);
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.used = true;
            return Some(entry.image.clone());
        }
        if self.bytes + size > MAX_BYTES {
            return None;
        }
        let image = Arc::new(key.render());
        self.bytes += size;
        self.entries.insert(
            key,
            Entry {
                image: image.clone(),
                used: true,
            },
        );
        Some(image)
    }

    pub(super) fn paint(
        &mut self,
        win: &mut Window,
        bounds: Bounds<Pixels>,
        mask: Mask,
        layer: Layer,
        scale: f32,
    ) {
        let key = Key {
            mask,
            layer,
            shift: if scale < 0.375 {
                2
            } else if scale < 0.75 {
                1
            } else {
                0
            },
        };
        if let Some(image) = self.texture(key)
            && win
                .paint_image_with_options(
                    bounds,
                    bounds,
                    Default::default(),
                    image,
                    0,
                    gpui::ImagePaintOptions {
                        // Sharp edges for legible cells, filtered density for distant samples.
                        sampling: if scale >= 1. {
                            gpui::ImageSampling::Nearest
                        } else {
                            gpui::ImageSampling::Linear
                        },
                        grayscale: false,
                    },
                )
                .is_ok()
        {
            return;
        }
        // On an exceptionally wide viewport, preserve relative coverage
        // even when the texture budget is exhausted.
        let (color, alpha) = match layer {
            Layer::Highlight(color) => (color & !255, color & 255),
            Layer::Presence(rgb) => (rgb << 8, 160),
        };
        win.paint_quad(gpui::fill(
            bounds,
            gpui::rgba(color | (mask.len() * alpha / 1024).max(alpha.min(3))),
        ));
    }

    pub(super) fn finish(&mut self) {
        self.entries.retain(|key, entry| {
            if std::mem::take(&mut entry.used) {
                return true;
            }
            self.bytes -= 4 * key.size().pow(2);
            false
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_masks_keep_coverage_at_each_resolution() {
        let mut mask = Mask::default();
        for i in [0, 1, 32, 33, 62, 1023] {
            mask.set(i, true);
        }
        for (layer, alpha) in [
            (Layer::Highlight(0x27f8d594), 148),
            (Layer::Highlight(0xffb537ac), 172),
        ] {
            let key = Key {
                mask,
                layer,
                shift: 0,
            };
            let full = key.render();
            let pixels = full.as_bytes(0).unwrap();
            assert_eq!(pixels.len(), 4096);
            for i in 0..1024 {
                assert_eq!(pixels[4 * i + 3], if mask.contains(i) { alpha } else { 0 });
            }
            let tiny = Key { shift: 2, ..key }.render();
            let pixels = tiny.as_bytes(0).unwrap();
            assert_eq!(pixels.len(), 256);
            for i in 0..64 {
                assert_eq!(
                    pixels[4 * i + 3],
                    match i {
                        0 => 4 * (alpha / 16),
                        7 | 63 => alpha / 16,
                        _ => 0,
                    }
                );
            }
            let small = Key { shift: 1, ..key }.render();
            let pixels = small.as_bytes(0).unwrap();
            assert_eq!(pixels.len(), 1024);
            for i in 0..256 {
                assert_eq!(
                    pixels[4 * i + 3],
                    match i {
                        0 => alpha,
                        15 | 255 => alpha / 4,
                        _ => 0,
                    }
                );
            }
        }
    }

    #[test]
    fn header_mask_uses_the_selected_color_and_preserves_holes() {
        let mut mask = Mask::default();
        mask.set(31, true);
        mask.set(1023, true);
        let key = Key {
            mask,
            layer: Layer::Presence(0x123456),
            shift: 0,
        };
        let full = key.render();
        for (i, pixel) in full
            .as_bytes(0)
            .unwrap()
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .enumerate()
        {
            assert_eq!(
                pixel,
                [0x56, 0x34, 0x12, if mask.contains(i) { 255 } else { 0 }]
            );
        }
        for shift in [1, 2] {
            let small = Key { shift, ..key }.render();
            let occupied = small
                .as_bytes(0)
                .unwrap()
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .filter(|p| p[3] > 0)
                .count();
            assert_eq!(occupied, 2);
        }
    }

    #[test]
    fn changing_only_alpha_invalidates_the_cached_texture() {
        let mut cache = MaskCache::default();
        let mut key = Key {
            mask: Mask::FULL,
            layer: Layer::Highlight(0x12345600),
            shift: 0,
        };
        let clear = cache.texture(key).unwrap();
        assert!(
            clear
                .as_bytes(0)
                .unwrap()
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .all(|p| p == [0x56, 0x34, 0x12, 0])
        );
        key.layer = Layer::Highlight(0x123456ff);
        let opaque = cache.texture(key).unwrap();
        assert!(!Arc::ptr_eq(&clear, &opaque));
        assert!(
            opaque
                .as_bytes(0)
                .unwrap()
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .all(|p| p == [0x56, 0x34, 0x12, 255])
        );
    }

    #[test]
    fn repeated_masks_share_images_and_obey_budget() {
        let mut cache = MaskCache::default();
        let mut key = Key {
            mask: Mask::FULL,
            layer: Layer::Highlight(0x27f8d594),
            shift: 0,
        };
        let a = cache.texture(key).unwrap();
        assert!(Arc::ptr_eq(&a, &cache.texture(key).unwrap()));
        assert_eq!(cache.bytes, 4096);
        key.layer = Layer::Highlight(0xffb537ac);
        assert!(!Arc::ptr_eq(&a, &cache.texture(key).unwrap()));
        cache.bytes = MAX_BYTES;
        key.mask.set(3, false);
        assert!(cache.texture(key).is_none());
    }
}
