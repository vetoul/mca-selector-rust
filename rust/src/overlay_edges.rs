//! One chunk of neighbouring samples for bilinear overlay rendering. Terrain
//! tiles and overlay values for the status line stay in the original 32 × 32 grid.
use super::{Metric, Overlay, Scope};
use crate::{
    selection::{Mask, Region},
    world::Layers,
};
use anyhow::Result;

pub(crate) struct Tile<'a> {
    pub layers: &'a Layers,
    pub region: Region,
    pub scope: Scope<'a>,
    pub preview: Option<(&'a crate::tiles::PreviewRows, &'a str)>,
}

pub(super) struct Grid {
    pub colors: [[[u8; 4]; 34]; 34],
    pub horizontal: [bool; 2],
    pub vertical: [bool; 2],
}

// Coordinates 1..=32 are the current region, 0 and 33 are the outside samples.
fn span(offset: i32) -> std::ops::RangeInclusive<usize> {
    match offset {
        -1 => 0..=0,
        1 => 33..=33,
        _ => 1..=32,
    }
}

fn slot(x: usize, z: usize) -> usize {
    ((z + 31) % 32) * 32 + (x + 31) % 32
}

fn samples(mask: &Mask, dx: i32, dz: i32) -> Mask {
    let mut result = Mask::default();
    for z in span(dz) {
        for x in span(dx) {
            let needed = *mask == Mask::FULL
                || (z.saturating_sub(2)..=z.min(31))
                    .any(|j| (x.saturating_sub(2)..=x.min(31)).any(|i| mask.contains(j * 32 + i)));
            if needed {
                result.set(slot(x, z), true);
            }
        }
    }
    result
}

impl Grid {
    pub fn new(center: &[u32; 1024]) -> Self {
        let colors = std::array::from_fn(|z| {
            let row = (z.clamp(1, 32) - 1) * 32;
            std::array::from_fn(|x| center[row + x.clamp(1, 32) - 1].to_le_bytes())
        });
        Self {
            colors,
            horizontal: [false; 2],
            vertical: [false; 2],
        }
    }

    pub fn extend(&mut self, overlay: &Overlay, tile: Tile<'_>, mask: &Mask) -> Result<()> {
        if !overlay.continuous || overlay.metric == Metric::Script {
            return Ok(());
        }
        // An absent file is a map boundary. Keep the local edge clamped there.
        // Diagonals can influence a pixel only when both adjacent sides exist.
        for (dx, dz) in [
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (-1, 1),
            (1, -1),
            (1, 1),
        ] {
            let ix = usize::from(dx > 0);
            let iz = usize::from(dz > 0);
            if dx != 0 && dz != 0 && !(self.horizontal[ix] && self.vertical[iz]) {
                continue;
            }
            let chunks = samples(mask, dx, dz);
            if chunks.is_empty() {
                continue;
            }
            tile.scope.check()?;
            let r = Region(tile.region.0 + dx, tile.region.1 + dz);
            let path = tile.layers.region.join(r.name());
            let cached = tile
                .preview
                .and_then(|(rows, dimension)| rows.neighbour(r, overlay, dimension, &path));
            let values = if let Some(values) = cached {
                values
            } else {
                match path.try_exists() {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(_) if tile.preview.is_some() => continue,
                    Err(error) => return Err(error.into()),
                }
                let scope = Scope {
                    chunks: Some(&chunks),
                    ..tile.scope
                };
                match overlay.read_scoped(tile.layers, r, scope) {
                    Ok(values) => values,
                    // A broken adjacent chunk must not hide a readable preview.
                    // Strict map exports still report the error.
                    Err(_) if tile.preview.is_some() => continue,
                    Err(error) => return Err(error),
                }
            };
            for z in span(dz) {
                for x in span(dx) {
                    self.colors[z][x] = overlay.color(values[slot(x, z)]).to_le_bytes();
                }
            }
            if dx == 0 {
                self.vertical[iz] = true;
            } else if dz == 0 {
                self.horizontal[ix] = true;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cropped_grid_reads_only_the_one_chunk_ring() {
        for i in 0..1024 {
            let (x, z) = Region(0, 0).chunk(i);
            let mut selected = Mask::default();
            selected.set(i, true);
            for dx in -1..=1 {
                for dz in -1..=1 {
                    if dx == 0 && dz == 0 {
                        continue;
                    }
                    let mut expected = Mask::default();
                    for a in x - 1..=x + 1 {
                        for b in z - 1..=z + 1 {
                            let (region, slot) = Region::at(a, b);
                            if region == Region(dx, dz) {
                                expected.set(slot, true);
                            }
                        }
                    }
                    assert_eq!(samples(&selected, dx, dz), expected, "{i} at {dx},{dz}");
                }
            }
        }
    }
}
