//! Draw each boundary once, even when thousands of regions are visible.
//! Use the camera's full precision until after subtracting the world origin.
use super::{Camera, quad};
use gpui::Window;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub chunks: bool,
    pub regions: bool,
}

impl Grid {
    pub const fn both(on: bool) -> Self {
        Self {
            chunks: on,
            regions: on,
        }
    }
    pub fn visible(self) -> bool {
        self.chunks || self.regions
    }
    /// A boundary divisible by 32 belongs to both grids. If the region
    /// grid is off, it still needs an ordinary chunk line at close zoom.
    fn lines(self, center: f64, scale: f64, extent: f32) -> impl Iterator<Item = (f32, u32)> {
        let chunks = self.chunks && scale >= 4.;
        let step = if chunks { 1 } else { 32 };
        let half = f64::from(extent) * 0.5;
        let first = ((center - half / scale) / step as f64).ceil() as i64;
        let end = ((center + half / scale) / step as f64).ceil() as i64;
        let end = if chunks || (self.regions && scale >= 0.125) {
            end
        } else {
            first
        };
        (first..end).map(move |index| {
            let chunk = index * step;
            let position = half + (chunk as f64 - center) * scale;
            let color = if self.regions && chunk % 32 == 0 {
                // Fade dense lines to keep distant terrain legible.
                let opacity = (scale * 78.).clamp(20., 86.) as u32;
                0xc3ebe900 | opacity
            } else if scale < 8. {
                0x06141e1c
            } else {
                0x06141e36
            };
            (position.round() as f32, color)
        })
    }

    pub(super) fn paint(self, win: &mut Window, cam: Camera, origin: (f32, f32), size: (f32, f32)) {
        let (left, top) = origin;
        let (w, h) = size;
        for (dx, color) in self.lines(cam.x, cam.scale, w) {
            quad(win, left + dx, top, 1., h, color);
        }
        for (dz, color) in self.lines(cam.z, cam.scale, h) {
            quad(win, left, top + dz, w, 1., color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn independent_lines_across_region_boundaries() {
        let mut grid = Grid::both(true);
        let lines = |grid: Grid| grid.lines(-32., 8., 32.).collect::<Vec<_>>();
        assert_eq!(
            lines(grid),
            [
                (0., 0x06141e36),
                (8., 0x06141e36),
                (16., 0xc3ebe956),
                (24., 0x06141e36)
            ]
        );
        grid.regions = false;
        assert_eq!(lines(grid)[2], (16., 0x06141e36));
        assert_eq!(grid.lines(-32., 3.99, 32.).count(), 0);
        grid.chunks = false;
        assert!(lines(grid).is_empty());
        grid.regions = true;
        assert_eq!(lines(grid), [(16., 0xc3ebe956)]);
    }

    #[test]
    fn grid_cost_scales_with_screen_edges_and_preserves_world_precision() {
        let grid = Grid::both(true);
        assert_eq!(grid.lines(0., 0.25, 1024.).count(), 128);
        assert_eq!(grid.lines(0., 0.00001, 4096.).count(), 0);
        let lines = grid.lines(1_850_000.125, 160., 160.).collect::<Vec<_>>();
        assert_eq!(lines, [(60., 0x06141e36)]);
        assert_eq!(grid.lines(0., 0.5, 16.).next().unwrap().1 & 255, 39);
    }
}
