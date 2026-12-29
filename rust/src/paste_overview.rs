//! Batch scattered paste markers at overview zoom. Keep source geometry
//! independent of pixel snapping, tint and GPU image reuse.
use super::{RenderImage, Window, quad, rect};
use image::RgbaImage;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct Overview {
    pub(super) columns: super::paste_runs::Columns,
    pub(super) markers: Markers,
}

// Two 2 MiB lists plus a single 16 MiB BGRA frame at most. Flush in
// batches even if the user selects millions of isolated regions.
const MAX_MARKERS: usize = 131_072;
const MAX_SIDE: i32 = 2048;
const MIN_MARKERS: usize = 4096;
// Above this density cost, drawing independent quads is cheaper than
// uploading a nearly empty image while panning at fractional scales.
const MAX_PIXELS_PER_MARKER: usize = 96;

// GPUI snaps both edges independently, with exact halves toward zero.
fn snap(x: f32, dpi: f32) -> i32 {
    ((x * dpi).abs() - 0.5).ceil().copysign(x) as i32
}

type Marker = [i32; 4];

#[derive(Default)]
pub(super) struct Markers {
    pending: Vec<Marker>,
    previous: Vec<Marker>,
    cached: Option<(u32, Arc<RenderImage>)>,
}

impl Markers {
    pub(super) fn push(&mut self, win: &mut Window, [x, y, w, h]: [f32; 4], color: u32) {
        if self.pending.len() == MAX_MARKERS {
            self.flush(win, color);
        }
        let dpi = win.scale_factor();
        self.pending
            .push([x, y, x + w, y + h].map(|n| snap(n, dpi)));
    }

    pub(super) fn flush(&mut self, win: &mut Window, color: u32) {
        let dpi = win.scale_factor();
        let logical = |[x, y, r, b]: Marker| [x, y, r - x, b - y].map(|n| n as f32 / dpi);
        if let Some((bounds, image)) = self.image(color) {
            let [x, y, w, h] = logical(bounds);
            let area = rect(x, y, w, h);
            if win
                .paint_image_with_options(
                    area,
                    area,
                    Default::default(),
                    image,
                    0,
                    gpui::ImagePaintOptions {
                        sampling: gpui::ImageSampling::Nearest,
                        grayscale: false,
                    },
                )
                .is_ok()
            {
                self.pending.clear();
                return;
            }
        }
        for &marker in &self.pending {
            let [x, y, w, h] = logical(marker);
            quad(win, x, y, w, h, color);
        }
        self.pending.clear();
    }

    fn image(&mut self, color: u32) -> Option<(Marker, Arc<RenderImage>)> {
        if self.pending.len() < MIN_MARKERS {
            self.cached = None;
            return None;
        }
        let [mut l, mut t, mut r, mut b] = self.pending[0];
        for &[x, y, right, bottom] in &self.pending {
            l = l.min(x);
            t = t.min(y);
            r = r.max(right);
            b = b.max(bottom);
        }
        let (width, height) = (r - l, b - t);
        if width > MAX_SIDE
            || height > MAX_SIDE
            || (width * height) as usize > self.pending.len() * MAX_PIXELS_PER_MARKER
        {
            self.cached = None;
            return None;
        }
        // Compare snapped footprints relative to the first marker. An
        // integral pan or drag can reuse the GPU image without an upload.
        let bounds = [l, t, r, b];
        if let Some((old, frame)) = &self.cached
            && *old == color
            && translated(&self.previous, &self.pending)
        {
            return Some((bounds, frame.clone()));
        }
        let data = raster(bounds, &self.pending, color);
        let frame = Arc::new(RenderImage::new([image::Frame::new(data)]));
        self.previous.clone_from(&self.pending);
        self.cached = Some((color, frame.clone()));
        Some((bounds, frame))
    }
}

fn translated(a: &[Marker], b: &[Marker]) -> bool {
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let dx = b[0][0] - a[0][0];
    let dy = b[0][1] - a[0][1];
    a.iter()
        .zip(b)
        .all(|(&[x, y, r, t], &other)| [x + dx, y + dy, r + dx, t + dy] == other)
}

fn raster([l, t, r, b]: Marker, markers: &[Marker], color: u32) -> RgbaImage {
    let width = (r - l) as usize;
    let mut pixels = RgbaImage::new(width as u32, (b - t) as u32);
    let [red, green, blue, alpha] = color.to_be_bytes();
    let keep = 255 - u16::from(alpha);
    // Preserve the opacity of overlapping markers, including the 3 px
    // minimum footprint for very distant regions. GPUI expects BGRA.
    let (dst, _) = pixels.as_mut().as_chunks_mut::<4>();
    for &[x, y, right, bottom] in markers {
        for row in (y - t)..(bottom - t) {
            let base = row as usize * width;
            for pixel in &mut dst[base + (x - l) as usize..base + (right - l) as usize] {
                let behind = (u16::from(pixel[3]) * keep + 127) / 255;
                *pixel = [blue, green, red, alpha + behind as u8];
            }
        }
    }
    pixels
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_pixels_snap_toward_origin() {
        for (n, expected) in [
            (0., 0),
            (0.25, 0),
            (0.26, 1),
            (0.75, 1),
            (0.76, 2),
            (13.25, 26),
        ] {
            assert_eq!(snap(n, 2.), expected);
            assert_eq!(snap(-n, 2.), -expected);
        }
        assert_eq!(snap(2., 1.25), 2);
        assert_eq!(snap(4., 1.5), 6);
    }

    #[test]
    fn overlapping_markers_preserve_transparency_and_tint() {
        let bounds = [-7, -5, 0, 0];
        let markers = [[-7, -5, -4, -2], [-5, -3, -2, 0], [-1, -4, 0, -1]];
        for alpha in [0u8, 1, 83, 172, 254, 255] {
            let color = u32::from_be_bytes([8, 40, 214, alpha]);
            let image = raster(bounds, &markers, color);
            for (x, y, px) in image.enumerate_pixels() {
                let (x, y) = (x as i32 - 7, y as i32 - 5);
                let count = markers
                    .iter()
                    .filter(|&&[l, t, r, b]| (l..r).contains(&x) && (t..b).contains(&y))
                    .count();
                let opacity = 1. - (1. - f64::from(alpha) / 255.).powi(count as i32);
                if count == 0 {
                    assert_eq!(px.0, [0; 4]);
                } else {
                    assert_eq!(px.0, [214, 40, 8, (opacity * 255.).round() as u8]);
                }
            }
        }
    }

    #[test]
    fn reuse_requires_the_same_snapped_shape_and_color() {
        let mut batch = Markers::default();
        let color = 0xffb537ac;
        for i in 0..MIN_MARKERS as i32 {
            let (x, y) = ((i % 64) * 4, (i / 64) * 4);
            batch.pending.push([x, y, x + 3, y + 3]);
        }
        let (bounds, first) = batch.image(color).unwrap();
        assert_eq!(bounds, [0, 0, 255, 255]);
        for [x, y, r, b] in &mut batch.pending {
            *x -= 17;
            *r -= 17;
            *y += 3;
            *b += 3;
        }
        let (bounds, moved) = batch.image(color).unwrap();
        assert_eq!(bounds, [-17, 3, 238, 258]);
        assert!(Arc::ptr_eq(&first, &moved));
        let (_, retinted) = batch.image(0xabcd1234).unwrap();
        assert!(!Arc::ptr_eq(&moved, &retinted));
        batch.pending[304][2] -= 1;
        let (_, resized) = batch.image(0xabcd1234).unwrap();
        assert!(!Arc::ptr_eq(&retinted, &resized));
        batch.pending[0][0] = -MAX_SIDE;
        assert!(batch.image(color).is_none());
        batch.pending.pop();
        assert!(batch.image(color).is_none());
        assert!(batch.cached.is_none());
    }
}
