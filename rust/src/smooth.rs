//! Smooth heatmaps on a padded 32×32 grid, aligned at pixel centers.
//! The original desktop export uses a 16× bilinear scale and half opacity.
//! Keep the rounding order explicit so edges and negative locations agree.
use super::edges::Grid;
use crate::selection::Mask;

pub(super) fn hue(value: f32) -> [u8; 3] {
    let h = (value - value.floor()) * 6.;
    let f = h - h.floor();
    let q = ((1. - f) * 255. + 0.5) as u8;
    let t = ((1. - (1. - f)) * 255. + 0.5) as u8;
    match h as u32 {
        0 => [255, t, 0],
        1 => [q, 255, 0],
        2 => [0, 255, t],
        3 => [0, q, 255],
        4 => [t, 0, 255],
        _ => [255, 0, q],
    }
}

/// A partial export needs the immediately adjacent sample outside its
/// rectangle. Cross-region samples are collected separately.
pub(super) fn neighbours(mask: &Mask) -> Mask {
    if *mask == Mask::FULL {
        return Mask::FULL;
    }
    let lines: [u32; 32] = std::array::from_fn(|i| {
        let row = (mask.0[i / 2] >> (32 * (i % 2))) as u32;
        row | (row << 1) | (row >> 1)
    });
    let mut result = Mask::default();
    for i in 0..32usize {
        let row = lines[i.saturating_sub(1)] | lines[i] | lines[(i + 1).min(31)];
        result.0[i / 2] |= (row as u64) << (32 * (i % 2));
    }
    result
}

#[derive(Copy, Clone)]
struct Axis {
    a: usize,
    b: usize,
    weight: u16,
    edge: bool,
}
impl Axis {
    fn sample(pixel: usize, stride: usize, extend: [bool; 2]) -> Self {
        let pos = (2 * pixel + 1) * stride;
        let left = (pos + 16).clamp(
            if extend[0] { 0 } else { 32 },
            if extend[1] { 33 * 32 } else { 32 * 32 },
        );
        Self {
            a: left / 32,
            b: (left / 32 + 1).min(33),
            weight: (left % 32) as u16,
            edge: (pos < 16 && !extend[0]) || (pos >= 1008 && !extend[1]),
        }
    }
    #[inline]
    fn interpolate(self, a: u16, b: u16, edge: bool) -> u16 {
        // At the outer half-chunk the affine scale clamps and truncates.
        // Interior samples round vertically first, then horizontally.
        (a * (32 - self.weight) + b * self.weight + if edge { 0 } else { 16 }) >> 5
    }
}

pub(super) fn paint(pixels: &mut [u8], grid: &Grid, stride: usize, mask: &Mask) {
    let width = 512 / stride;
    let side = 16 / stride;
    let rgba = pixels.as_chunks_mut::<4>().0;
    let horizontal: [Axis; 512] = std::array::from_fn(|i| Axis::sample(i, stride, grid.horizontal));
    let colors = &grid.colors;
    for y in 0..width {
        let selected = (mask.0[(y / side) / 2] >> (32 * ((y / side) % 2))) as u32;
        if selected == 0 {
            continue;
        }
        let v = Axis::sample(y, stride, grid.vertical);
        let mut column = [[0u16; 3]; 34];
        for (x, tint) in column.iter_mut().enumerate() {
            for (c, channel) in tint.iter_mut().enumerate() {
                *channel =
                    v.interpolate(colors[v.a][x][c].into(), colors[v.b][x][c].into(), v.edge);
            }
        }
        let line = &mut rgba[y * width..(y + 1) * width];
        for (x, p) in line.iter_mut().enumerate() {
            if selected & (1 << (x / side)) == 0 {
                continue;
            }
            let h = horizontal[x];
            for c in 0..3 {
                // Horizontal edge samples also require a truncated vertical
                // interpolation. Interior samples use rounded values even
                // when the first or last column contributes one endpoint.
                let tint = if h.edge {
                    v.interpolate(colors[v.a][h.a][c].into(), colors[v.b][h.a][c].into(), true)
                } else {
                    h.interpolate(column[h.a][c], column[h.b][c], v.edge)
                };
                p[c] = ((tint * 128 + 127) / 255 + (p[c] as u16 * 127 + 127) / 255) as u8;
            }
            p[3] = (128 + (p[3] as u16 * 127 + 127) / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolation_neighbours_stay_in_their_region() {
        for i in 0..1024usize {
            let mut mask = Mask::default();
            mask.set(i, true);
            let mut expected = Mask::default();
            for z in (i / 32).saturating_sub(1)..=(i / 32 + 1).min(31) {
                for x in (i % 32).saturating_sub(1)..=(i % 32 + 1).min(31) {
                    expected.set(z * 32 + x, true);
                }
            }
            assert_eq!(neighbours(&mask), expected, "slot {i}");
        }
    }

    #[test]
    fn smoothing_respects_alpha_and_coverage_at_all_preview_strides() {
        let colors = std::array::from_fn(|i| {
            u32::from_le_bytes([(i % 32 * 8) as u8, (i / 32 * 8) as u8, 255, 255])
        });
        let colors = Grid::new(&colors);
        let mut mask = Mask::default();
        for i in [0, 31, 32, 122, 125, 126, 1023] {
            mask.set(i, true);
        }
        for stride in [1, 2, 4, 8, 16] {
            let side = 16 / stride;
            let width = 32 * side;
            let mut full = vec![0; width * width * 4];
            let mut partial = full.clone();
            paint(&mut full, &colors, stride, &Mask::FULL);
            paint(&mut partial, &colors, stride, &mask);
            for (i, p) in partial.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (i % width, i / width);
                let index = (y / side) * 32 + x / side;
                if mask.contains(index) {
                    assert_eq!(p, &full[4 * i..4 * i + 4]);
                    assert_eq!(&p[2..], &[128, 128]);
                } else {
                    assert_eq!(*p, [0; 4]);
                }
            }
        }
    }
}
