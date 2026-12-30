//! Draw a partially selected region with one small image at distant zoom.
//! Entries are shared across regions with the same mask. The image key is
//! independent of pan position, camera scale and the paste offset.
use super::{Mask, RenderImage, Window};
use gpui::{Bounds, Pixels};
use std::{collections::HashMap, sync::Arc};

const MAX_BYTES: usize = 16 * 1024 * 1024;

#[derive(Copy, Clone)]
pub(super) enum Layer {
    Highlight(u32),
    Presence(u32),
}

impl Layer {
    fn rgba(self) -> u32 {
        match self {
            Self::Highlight(color) | Self::Presence(color) => color,
        }
    }

    // If no texture fits, spread the tint over the region in proportion to
    // coverage. Preserve the existing lighter fallback for occupied chunks.
    fn fallback(self, occupied: u32) -> u32 {
        let color = self.rgba();
        let opacity = color & 255;
        let alpha = match self {
            Self::Highlight(_) => opacity,
            Self::Presence(_) => (opacity * 160 + 127) / 255,
        };
        (color & !255) | (occupied * alpha / 1024).max(alpha.min(3))
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Hash)]
struct Key {
    mask: Mask,
    rgba: u32,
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
        let mut bgra = (self.rgba >> 8).to_le_bytes();
        let alpha = self.rgba as u8;
        let mut data = image::RgbaImage::from_pixel(side as u32, side as u32, image::Rgba(bgra));
        if self.shift != 0 {
            downsample(self.mask, self.shift, alpha, data.as_mut());
        } else {
            bgra[3] = alpha;
            for i in self.mask.indices() {
                data.as_mut()[4 * i..4 * i + 4].copy_from_slice(&bgra);
            }
        }
        RenderImage::new([image::Frame::new(data)])
    }
}

fn downsample(mask: Mask, shift: u32, alpha: u8, pixels: &mut [u8]) {
    // Each word holds two rows of 32 chunks. Count adjacent columns in
    // parallel, then scale once per texel so low opacities survive rounding.
    let pairs = |bits: u64| {
        const EVEN: u64 = 0x5555_5555_5555_5555;
        (bits & EVEN) + ((bits >> 1) & EVEN)
    };
    let alpha = u32::from(alpha);
    if shift == 1 {
        let (rows, _) = pixels.as_chunks_mut::<{ 16 * 4 }>();
        for (row, bits) in rows.iter_mut().zip(mask.0) {
            if bits == 0 {
                continue;
            }
            if bits.is_power_of_two() {
                let x = (bits.trailing_zeros() as usize % 32) / 2;
                row[4 * x + 3] = ((alpha + 2) / 4) as u8;
                continue;
            }
            let mut counts = pairs(bits);
            for texel in row.as_chunks_mut::<4>().0 {
                let n = (counts as u32 & 3) + ((counts >> 32) as u32 & 3);
                texel[3] = ((n * alpha + 2) / 4) as u8;
                counts >>= 2;
            }
        }
    } else {
        debug_assert_eq!(shift, 2);
        // Up to eight chunks fit in a 4x2 rectangle, so adding the two
        // rows cannot carry into the next four-bit count. Combine the
        // top and bottom counts separately below, where 16 is possible.
        let rectangles = |bits| {
            const HALF: u64 = 0x3333_3333_3333_3333;
            let p = pairs(bits);
            let quads = (p & HALF) + ((p >> 2) & HALF);
            quads as u32 + (quads >> 32) as u32
        };
        let (rows, _) = pixels.as_chunks_mut::<{ 8 * 4 }>();
        for (row, &[a, b]) in rows.iter_mut().zip(mask.0.as_chunks::<2>().0) {
            let mut top = rectangles(a);
            let mut bottom = rectangles(b);
            for texel in row.as_chunks_mut::<4>().0 {
                let n = (top & 15) + (bottom & 15);
                texel[3] = ((n * alpha + 8) / 16) as u8;
                top >>= 4;
                bottom >>= 4;
            }
        }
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
        if layer.rgba() & 255 == 0 {
            return;
        }
        let key = Key {
            mask,
            rgba: layer.rgba(),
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
        win.paint_quad(gpui::fill(bounds, gpui::rgba(layer.fallback(mask.len()))));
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
                rgba: layer.rgba(),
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
                        0 => alpha / 4,
                        7 | 63 => (alpha + 8) / 16,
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
    fn low_detail_opacity_tracks_occupied_area_at_every_resolution() {
        let mut cache = MaskCache::default();
        for shift in [0, 1, 2] {
            let side = 1 << shift;
            let area = side * side;
            let mut mask = Mask::default();
            for i in 0..area {
                mask.set(32 * (i / side) + i % side, true);
                for alpha in [0, 1, 15, 64, 127, 128, 254, 255] {
                    let image = cache
                        .texture(Key {
                            mask,
                            shift,
                            rgba: Layer::Presence(0x12345600 | alpha).rgba(),
                        })
                        .unwrap();
                    let pixels = image.as_bytes(0).unwrap();
                    let scaled = ((i + 1) * alpha as usize + area / 2) / area;
                    assert_eq!(&pixels[..4], &[0x56, 0x34, 0x12, scaled as u8]);
                    assert_eq!(pixels[7], 0, "empty neighbor");
                }
            }
        }
    }

    #[test]
    fn reduced_masks_match_per_chunk_coverage() {
        let mut seed = 0x91d7_89eb_a026_7ff5u64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for alpha in 0..=255u8 {
            let mask = Mask(std::array::from_fn(|i| match i % 6 {
                0 => 0,
                1 => 1 << (next() % 64),
                2 => next() & next() & next(),
                3 => next(),
                4 => next() | next() | next(),
                _ => u64::MAX,
            }));
            for shift in [1, 2] {
                let side = 32 >> shift;
                let area = 1u16 << (2 * shift);
                let mut counts = vec![0u16; side * side];
                for i in mask.indices() {
                    counts[((i / 32) >> shift) * side + ((i % 32) >> shift)] += 1;
                }
                let image = Key {
                    mask,
                    shift,
                    rgba: 0x12345600 | u32::from(alpha),
                }
                .render();
                let pixels = image.as_bytes(0).unwrap();
                for (i, n) in counts.into_iter().enumerate() {
                    let expected = (n * u16::from(alpha) + area / 2) / area;
                    assert_eq!(
                        pixels[4 * i + 3],
                        expected as u8,
                        "alpha {alpha}, shift {shift}, pixel {i}"
                    );
                }
            }
        }
    }

    #[test]
    fn low_detail_budget_fallback_respects_opacity() {
        for (alpha, expected) in [(0, 0), (128, 80), (255, 160)] {
            let layer = Layer::Presence(0x12345600 | alpha);
            assert_eq!(layer.fallback(1024), 0x12345600 | expected);
            assert_eq!(layer.fallback(512), 0x12345600 | (expected / 2));
        }
    }

    #[test]
    fn header_mask_uses_the_selected_color_and_preserves_holes() {
        let mut mask = Mask::default();
        mask.set(31, true);
        mask.set(1023, true);
        let key = Key {
            mask,
            rgba: Layer::Presence(0x123456ff).rgba(),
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
            rgba: 0x12345600,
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
        key.rgba = 0x123456ff;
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
            rgba: Layer::Highlight(0x27f8d594).rgba(),
            shift: 0,
        };
        let a = cache.texture(key).unwrap();
        key.rgba = Layer::Presence(0x27f8d594).rgba();
        assert!(Arc::ptr_eq(&a, &cache.texture(key).unwrap()));
        assert_eq!(cache.bytes, 4096);
        key.rgba = 0xffb537ac;
        assert!(!Arc::ptr_eq(&a, &cache.texture(key).unwrap()));
        cache.bytes = MAX_BYTES;
        key.mask.set(3, false);
        assert!(cache.texture(key).is_none());
    }
}
