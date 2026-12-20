//! Draw a partially selected region with one small image at distant zoom.
//! Entries are shared across regions with the same mask. The image key is
//! independent of pan position, camera scale and the paste offset.
use super::{Mask, RenderImage, Window};
use gpui::{Bounds, Pixels};
use std::{collections::HashMap, sync::Arc};

const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
pub(super) enum Layer {
    Selection,
    Paste,
}

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
struct Key {
    mask: Mask,
    layer: Layer,
    half: bool,
}

impl Key {
    fn size(self) -> usize {
        if self.half { 16 } else { 32 }
    }

    fn render(self) -> RenderImage {
        let side = self.size();
        // GPUI uses BGRA. Keep the hue even on transparent texels so
        // linear filtering does not darken the edge of a selection.
        let mut bgra = match self.layer {
            Layer::Selection => [0xd5, 0xf8, 0x27, 0],
            Layer::Paste => [0x37, 0xb5, 0xff, 0],
        };
        let alpha = match self.layer {
            Layer::Selection => 148u8,
            Layer::Paste => 172,
        };
        let mut data = image::RgbaImage::from_pixel(side as u32, side as u32, image::Rgba(bgra));
        if self.half {
            // Below one pixel per chunk, retain coverage without aliasing
            // out isolated chunks. Aggregate each group of four samples.
            for i in self.mask.indices() {
                let pixel = (i / 64) * 16 + (i % 32) / 2;
                data.as_mut()[4 * pixel + 3] += alpha / 4;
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
            half: scale < 0.75,
        };
        if let Some(image) = self.texture(key)
            && win
                .paint_image(bounds, bounds, Default::default(), image, 0, false)
                .is_ok()
        {
            return;
        }
        // On an exceptionally wide viewport, preserve relative coverage
        // even when the texture budget is exhausted.
        let color = match layer {
            Layer::Selection => 0x27f8d500,
            Layer::Paste => 0xffb53700,
        };
        win.paint_quad(gpui::fill(
            bounds,
            gpui::rgba(color | (mask.len() * 160 / 1024).max(3)),
        ));
    }

    pub(super) fn finish(&mut self, win: &mut Window) {
        self.entries.retain(|key, entry| {
            if std::mem::take(&mut entry.used) {
                return true;
            }
            self.bytes -= 4 * key.size().pow(2);
            let _ = win.drop_image(entry.image.clone());
            false
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_masks_keep_coverage_in_both_resolutions() {
        let mut mask = Mask::default();
        for i in [0, 1, 32, 33, 62, 1023] {
            mask.set(i, true);
        }
        for (layer, alpha) in [(Layer::Selection, 148), (Layer::Paste, 172)] {
            let key = Key {
                mask,
                layer,
                half: false,
            };
            let full = key.render();
            let pixels = full.as_bytes(0).unwrap();
            assert_eq!(pixels.len(), 4096);
            for i in 0..1024 {
                assert_eq!(pixels[4 * i + 3], if mask.contains(i) { alpha } else { 0 });
            }
            let small = Key { half: true, ..key }.render();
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
    fn repeated_masks_share_images_and_obey_budget() {
        let mut cache = MaskCache::default();
        let mut key = Key {
            mask: Mask::FULL,
            layer: Layer::Selection,
            half: false,
        };
        let a = cache.texture(key).unwrap();
        assert!(Arc::ptr_eq(&a, &cache.texture(key).unwrap()));
        assert_eq!(cache.bytes, 4096);
        key.layer = Layer::Paste;
        assert!(!Arc::ptr_eq(&a, &cache.texture(key).unwrap()));
        cache.bytes = MAX_BYTES;
        key.mask.set(3, false);
        assert!(cache.texture(key).is_none());
    }
}
