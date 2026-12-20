//! Stream PNG scanlines in region order without allocating the entire world image.
use crate::{
    overlay::Overlay,
    selection::{Mask, Region, Selection},
    tiles::{Display, Tiles, WIDTH},
    world::World,
    write_progress::WriteProgress,
};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::{collections::BTreeMap, io::Write, path::Path};

const STRIP_BYTES: usize = 16 * 1024 * 1024;
const MAX_WIDTH: usize = STRIP_BYTES / (16 * 4);

struct Layout {
    left: i32,
    top: i32,
    width: usize,
    height: usize,
    rows: BTreeMap<i32, Vec<(Region, Mask)>>,
}
impl Layout {
    fn new(chosen: Selection) -> Result<Self> {
        let mut rows: BTreeMap<i32, Vec<(Region, Mask)>> = BTreeMap::new();
        let mut lo = (i32::MAX, i32::MAX);
        let mut hi = (i32::MIN, i32::MIN);
        for (r, m) in chosen.regions {
            rows.entry(r.1).or_default().push((r, m));
            let mut include = |i| {
                let (x, z) = r.chunk(i);
                lo = (lo.0.min(x), lo.1.min(z));
                hi = (hi.0.max(x), hi.1.max(z));
            };
            if let Some((first, last)) = m.bounds() {
                include(first);
                include(last);
            }
        }
        ensure!(hi.0 >= lo.0, "no terrain chunks selected");
        let width = (hi.0 - lo.0 + 1) as usize * 16;
        let height = (hi.1 - lo.1 + 1) as usize * 16;
        ensure!(
            width <= MAX_WIDTH && height <= i32::MAX as usize && width * height <= 1usize << 32,
            "PNG exceeds 262144 pixels wide or 4 gigapixels. Export a smaller area."
        );
        Ok(Self {
            left: lo.0,
            top: lo.1,
            width,
            height,
            rows,
        })
    }
    fn copy(&self, pixels: &mut [u8], top: i32, r: Region, mask: Mask, tile: &[u8]) {
        let end = top + (pixels.len() / (64 * self.width)) as i32;
        for i in mask.indices() {
            let (x, z) = r.chunk(i);
            if z < top || z >= end {
                continue;
            }
            let src = ((i / 32) * WIDTH + i % 32) * 64;
            let dst = (((z - top) as usize) * self.width + (x - self.left) as usize) * 64;
            for line in 0..16 {
                let src = src + line * WIDTH * 4;
                let dst = dst + line * self.width * 4;
                pixels[dst..dst + 64].copy_from_slice(&tile[src..src + 64]);
            }
        }
    }
    fn write(
        &self,
        out: &mut impl Write,
        workers: &mut [Tiles],
        overlay: Option<Overlay>,
        progress: &WriteProgress,
    ) -> Result<()> {
        // Keep strips chunk-aligned. A strip never crosses a region boundary.
        let strip_rows = (STRIP_BYTES / (self.width * 64))
            .min(32)
            .min(self.height / 16);
        let mut pixels = vec![0; strip_rows * self.width * 64];
        let mut top = self.top;
        let bottom = top + (self.height / 16) as i32;
        progress.layer("PNG", self.height)?;
        while top < bottom {
            progress.check()?;
            let rows = (32 - top.rem_euclid(32))
                .min(bottom - top)
                .min(strip_rows as i32);
            let strip = &mut pixels[..rows as usize * self.width * 64];
            strip.fill(0);
            if let Some(columns) = self.rows.get(&(top >> 5)) {
                for batch in columns.chunks(workers.len()) {
                    progress.check()?;
                    let images = workers
                        .par_iter_mut()
                        .zip(batch.par_iter())
                        .map(|(tiles, (r, _))| {
                            if overlay.is_some() {
                                Ok(tiles.render(*r, overlay.clone())?.pixels)
                            } else {
                                tiles.tile(*r)
                            }
                        })
                        .collect::<Result<Vec<_>>>()?;
                    for (&(r, mask), tile) in batch.iter().zip(images) {
                        self.copy(strip, top, r, mask, &tile);
                    }
                }
            }
            progress.check()?;
            out.write_all(strip)?;
            progress.advance(rows as usize * 16);
            top += rows;
        }
        Ok(())
    }
}

pub fn export_image(
    world: &World,
    selection: &Selection,
    output: &Path,
    db: &Path,
    display: Display,
) -> Result<()> {
    export_with_overlay(world, selection, output, db, display, None)
}

pub fn export_with_overlay(
    world: &World,
    selection: &Selection,
    output: &Path,
    db: &Path,
    display: Display,
    overlay: Option<Overlay>,
) -> Result<()> {
    export_tracked(
        world,
        selection,
        output,
        db,
        display,
        overlay,
        &WriteProgress::default(),
    )
}

/// Reports progress in encoded scanlines. Completed cache entries are reusable.
pub fn export_tracked(
    world: &World,
    selection: &Selection,
    output: &Path,
    db: &Path,
    display: Display,
    overlay: Option<Overlay>,
    progress: &WriteProgress,
) -> Result<()> {
    progress.save_file(output, |file| {
        let layout = Layout::new(world.selected(selection))?;
        let workers = layout
            .rows
            .values()
            .map(Vec::len)
            .max()
            .unwrap_or(1)
            .min(rayon::current_num_threads())
            .min(4);
        let mut workers = (0..workers)
            .map(|_| Tiles::open_world(world, db, display))
            .collect::<Result<Vec<_>>>()?;
        let mut encoder = png::Encoder::new(file, layout.width as u32, layout.height as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut png = encoder.write_header()?;
        let mut stream = png.stream_writer_with_size(128 * 1024)?;
        layout.write(&mut stream, &mut workers, overlay, progress)?;
        stream.finish()?;
        png.finish()?;
        Ok(())
    })
}
