//! Highlight selected positions with no terrain tile. Keep them out of the
//! render queue, terrain progress, cache budget and generated chunk count.
use super::{Mask, Region, Selection, Stroke, Visible, gap};

#[derive(Default)]
pub struct EmptyHighlights {
    pub(super) solid: Vec<[i32; 4]>,
    pub(super) partial: Vec<(Region, Mask)>,
}

impl Visible {
    /// On the terrain map, every visible region is at least eight pixels
    /// wide. Visit only the gaps already identified by the camera index.
    pub fn empty_highlights(
        &self,
        selection: &Selection,
        stroke: Option<&Stroke>,
    ) -> EmptyHighlights {
        let mut out = EmptyHighlights::default();
        if selection.regions.is_empty() && stroke.is_none() {
            if selection.inverted {
                out.solid.extend_from_slice(&self.missing);
            }
            return out;
        }
        for &[left, top, right, bottom] in self.missing.iter() {
            for x in left..right {
                let mut entries = selection
                    .regions
                    .range(Region(x, top)..Region(x, bottom))
                    .peekable();
                let mut start = top;
                for z in top..bottom {
                    let r = Region(x, z);
                    let raw = entries
                        .next_if(|(k, _)| **k == r)
                        .map_or_else(Mask::default, |(_, m)| **m);
                    let base = if selection.inverted {
                        raw.inverted()
                    } else {
                        raw
                    };
                    let mask = stroke.map_or(base, |brush| brush.preview(r, base));
                    if mask != Mask::FULL {
                        gap(&mut out.solid, x, start, z);
                        start = z + 1;
                        if !mask.is_empty() {
                            out.partial.push((r, mask));
                        }
                    }
                }
                gap(&mut out.solid, x, start, bottom);
            }
        }
        out
    }
}

/// Project only explicit keys when zoomed out. The viewport may span
/// trillions of vacant regions. Terrain markers have higher alpha and
/// always win when several regions project onto the same pixel.
pub(super) fn overview(
    image: &mut image::RgbaImage,
    camera: super::Camera,
    selection: &Selection,
    stroke: Option<&Stroke>,
    colors: [u32; 2],
) {
    let tint = |full: bool| {
        let [b, g, r, _] = colors[usize::from(full)].to_le_bytes();
        [b, g, r, 124]
    };
    let (w, h) = image.dimensions();
    let pixels = image.as_mut().as_chunks_mut::<4>().0;
    if selection.inverted {
        for p in pixels.iter_mut() {
            if p[3] == 0 {
                *p = tint(true);
            }
        }
    }
    let span = |index: i32, center: f64, extent: f64, px: u32| {
        let scale = camera.scale * f64::from(px) / extent;
        let start = (f64::from(index) * 32. - center) * scale + f64::from(px) / 2.;
        let end = (start + 32. * scale).round().max(start.round() + 1.);
        (start.round() as u32).min(px)..(end as u32).min(px)
    };
    let [left, top, right, bottom] = camera.region_bounds();
    let range = Region(left, top)..=Region(right, bottom);
    let keys = selection.regions.range(range).map(|(&r, m)| (r, **m));
    let touched = stroke
        .into_iter()
        .flat_map(|brush| brush.touched_regions([left, top, right, bottom]))
        .map(|&r| {
            (
                r,
                selection
                    .regions
                    .get(&r)
                    .map_or_else(Mask::default, |m| **m),
            )
        });
    for (r, raw) in keys.chain(touched) {
        if !(top..=bottom).contains(&r.1) {
            continue;
        }
        let base = if selection.inverted {
            raw.inverted()
        } else {
            raw
        };
        let mask = stroke.map_or(base, |s| s.preview(r, base));
        if mask.is_empty() && !selection.inverted {
            continue;
        }
        let color = if mask.is_empty() {
            [0; 4]
        } else {
            tint(mask == Mask::FULL)
        };
        let xs = span(r.0, camera.x, camera.width, w);
        for y in span(r.1, camera.z, camera.height, h) {
            let row = (y * w) as usize;
            for p in &mut pixels[row + xs.start as usize..row + xs.end as usize] {
                if p[3] <= 124 {
                    *p = color;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewport::Camera;

    #[test]
    fn empty_positions_merge_adjacent_gaps_and_clip_masks() {
        let visible = Visible {
            missing: std::sync::Arc::new(vec![[-2, 0, 2, 1]]),
            ..Default::default()
        };
        let mut s = Selection::default();
        for x in -2..0 {
            s.set_mask(Region(x, 0), Mask::FULL);
        }
        s.set(7, 8, true);
        s.set(64, 8, true);
        s.set(7, 32, true);
        let highlights = visible.empty_highlights(&s, None);
        assert_eq!(highlights.solid, [[-2, 0, 0, 1]]);
        assert_eq!(highlights.partial, [(Region(0, 0), s.mask(Region(0, 0)))]);
        s.inverted = true;
        let highlights = visible.empty_highlights(&s, None);
        assert_eq!(highlights.solid, [[1, 0, 2, 1]]);
        assert_eq!(highlights.partial, [(Region(0, 0), s.mask(Region(0, 0)))]);
    }

    #[test]
    fn empty_positions_overview_leaves_terrain_markers_intact() {
        let camera = Camera {
            width: 16.,
            height: 8.,
            scale: 0.1,
            ..Default::default()
        };
        let mut s = Selection::default();
        s.set_mask(Region(-1, 0), Mask::FULL);
        s.set(4, 6, true);
        let marker = image::Rgba([4, 5, 6, 255]);
        for inverted in [false, true] {
            s.inverted = inverted;
            let mut pixels = image::RgbaImage::new(16, 8);
            pixels.put_pixel(6, 5, marker);
            overview(&mut pixels, camera, &s, None, [0x010203, 0x040506]);
            assert_eq!(pixels[(6, 5)], marker);
            assert_eq!(pixels[(7, 5)].0[3] == 0, inverted);
            assert_eq!(pixels[(8, 5)].0, [3, 2, 1, 124]);
            assert_eq!(pixels[(15, 0)].0[3] != 0, inverted);
        }
    }
}
