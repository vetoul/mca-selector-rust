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
use std::{
    collections::BTreeMap,
    io::{Read, Seek, Write},
    path::Path,
};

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
    fn new(world: &World, chosen: &Selection) -> Result<Self> {
        let mut rows: BTreeMap<i32, Vec<(Region, Mask)>> = BTreeMap::new();
        let mut lo = (i32::MAX, i32::MAX);
        let mut hi = (i32::MIN, i32::MIN);
        let mut add = |r: Region, m: Mask, available: bool| {
            let Some((first, last)) = m.bounds() else {
                return;
            };
            if available {
                rows.entry(r.1).or_default().push((r, m));
            }
            let mut include = |i| {
                let (x, z) = r.chunk(i);
                lo = (lo.0.min(x), lo.1.min(z));
                hi = (hi.0.max(x), hi.1.max(z));
            };
            include(first);
            include(last);
        };
        if chosen.inverted {
            // A complement has no finite edges. Use the generated chunks
            // that survive the exclusion, as for whole-world export.
            for (&r, &present) in &world.regions {
                add(r, present.intersect(chosen.mask(r)), true);
            }
        } else {
            // Positive selections define the canvas before looking at the
            // terrain. Missing files contribute transparent margins without
            // scheduling a read. Vacant slots still take an overlay tint.
            for (&r, &mask) in &chosen.regions {
                Region::new(r.0, r.1)?;
                add(r, mask, world.regions.contains_key(&r));
            }
        }
        ensure!(hi.0 >= lo.0, "no chunks selected");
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
    // Copy each contiguous run in one operation per scanline, including
    // complete rows. The source starts at the first local chunk row in-band.
    fn copy(&self, out: &mut [u8], r: Region, mask: &Mask, start: usize, src: &[u8]) {
        let pitch = self.width * 4;
        for (offset, tile_row) in src.as_chunks::<TILE_ROW>().0.iter().enumerate() {
            let mut bits = selected_columns(mask, start + offset);
            while bits != 0 {
                let x = bits.trailing_zeros() as usize;
                let len = (bits >> x).trailing_ones() as usize;
                let stop = x + len;
                bits = if stop == 32 {
                    0
                } else {
                    bits & (u32::MAX << stop)
                };
                let dx = (r.0 * 32 + x as i32 - self.left) as usize;
                for (line, row) in tile_row.as_chunks::<{ WIDTH * 4 }>().0.iter().enumerate() {
                    let dest = (offset * 16 + line) * pitch + dx * 64;
                    out[dest..dest + len * 64].copy_from_slice(&row[x * 64..stop * 64]);
                }
            }
        }
    }

    fn write(
        &self,
        out: &mut impl Write,
        workers: &mut [Tiles],
        overlay: Option<Overlay>,
        progress: &WriteProgress,
        scratch: &Path,
    ) -> Result<()> {
        let strip_rows = (STRIP_BYTES / (self.width * 64))
            .min(32)
            .min(self.height / 16);
        let mut pixels = vec![0; strip_rows * self.width * 64];
        let mut top = self.top;
        let bottom = top + (self.height / 16) as i32;
        progress.layer("PNG", self.height)?;
        while top < bottom {
            progress.check()?;
            let start = top.rem_euclid(32) as usize;
            let rows = (32 - start).min((bottom - top) as usize);
            let columns = self
                .rows
                .get(&(top >> 5))
                .map(Vec::as_slice)
                .unwrap_or_default();
            let extra = rows.div_ceil(strip_rows) - 1;
            let mut pending: Vec<_> = (0..extra)
                .map(|_| Band::new(scratch, SPOOL_BYTES / extra))
                .collect();
            pixels.fill(0);
            for (batch_id, batch) in columns.chunks(workers.len().max(1)).enumerate() {
                let images = workers
                    .par_iter_mut()
                    .zip(batch.par_iter())
                    .map(|(tiles, (r, mask))| {
                        tiles.export_tile(*r, mask, overlay.as_ref(), progress)
                    })
                    .collect::<Result<Vec<_>>>()?;
                for (i, ((r, mask), tile)) in batch.iter().zip(images).enumerate() {
                    progress.check()?;
                    let area = &tile[start * TILE_ROW..(start + rows) * TILE_ROW];
                    let mut slices = area.chunks(strip_rows * TILE_ROW);
                    self.copy(&mut pixels, *r, mask, start, slices.next().unwrap());
                    for (index, (band, slice)) in pending.iter_mut().zip(slices).enumerate() {
                        let y = start + (index + 1) * strip_rows;
                        if (y..y + slice.len() / TILE_ROW).any(|z| selected_columns(mask, z) != 0) {
                            band.store(batch_id * workers.len() + i, slice)?;
                        }
                    }
                }
            }
            let mut flush = |pixels: &[u8], n: usize| -> Result<()> {
                progress.check()?;
                out.write_all(&pixels[..n * self.width * 64])?;
                progress.advance(n * 16);
                Ok(())
            };
            flush(&pixels, rows.min(strip_rows))?;
            for (index, mut band) in pending.into_iter().enumerate() {
                let offset = (index + 1) * strip_rows;
                let n = (rows - offset).min(strip_rows);
                pixels.fill(0);
                band.read(n, |column, slice| {
                    progress.check()?;
                    let (r, mask) = &columns[column];
                    self.copy(&mut pixels, *r, mask, start + offset, slice);
                    Ok(())
                })?;
                flush(&pixels, n)?;
            }
            top += rows as i32;
        }
        Ok(())
    }
}

const TILE_ROW: usize = 16 * WIDTH * 4;
const SPOOL_BYTES: usize = 4 * 1024 * 1024;

fn selected_columns(mask: &Mask, row: usize) -> u32 {
    (mask.0[row / 2] >> (32 * (row % 2))) as u32
}

/// PNG order needs all columns of the first band before the next band.
/// Store only the later pieces of this region row. Each band is sequential
/// even on disk, and is dropped as soon as its scanlines have been written.
struct Band {
    data: tempfile::SpooledTempFile,
    parts: Vec<(usize, usize)>,
}
impl Band {
    fn new(directory: &Path, limit: usize) -> Self {
        Self {
            data: tempfile::spooled_tempfile_in(limit, directory),
            parts: vec![],
        }
    }
    fn store(&mut self, column: usize, pixels: &[u8]) -> Result<()> {
        let bytes = lz4_flex::block::compress(pixels);
        self.data.write_all(&bytes)?;
        self.parts.push((column, bytes.len()));
        Ok(())
    }
    fn read(
        &mut self,
        rows: usize,
        mut visit: impl FnMut(usize, &[u8]) -> Result<()>,
    ) -> Result<()> {
        self.data.rewind()?;
        let mut bytes = Vec::new();
        let mut pixels = vec![0; rows * TILE_ROW];
        for &(column, len) in &self.parts {
            bytes.resize(len, 0);
            self.data.read_exact(&mut bytes)?;
            let n = lz4_flex::block::decompress_into(&bytes, &mut pixels)?;
            ensure!(n == pixels.len(), "invalid temporary PNG band");
            visit(column, &pixels)?;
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
        let layout = Layout::new(world, selection)?;
        let workers = layout
            .rows
            .values()
            .map(Vec::len)
            .max()
            .unwrap_or_default()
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
        layout.write(
            &mut stream,
            &mut workers,
            overlay,
            progress,
            output.parent().unwrap_or_else(|| Path::new(".")),
        )?;
        stream.finish()?;
        png.finish()?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn band_spill_round_trips_non_consecutive_columns_in_order() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let first = (0..TILE_ROW * 3)
            .map(|i| ((i * 73) ^ (i / 7)) as u8)
            .collect::<Vec<_>>();
        let second = vec![42; TILE_ROW * 3];
        for limit in [1, SPOOL_BYTES] {
            let mut band = Band::new(dir.path(), limit);
            band.store(1, &first)?;
            band.store(512, &second)?;
            assert_eq!(band.data.is_rolled(), limit == 1);
            let mut columns = Vec::new();
            band.read(3, |column, data| {
                columns.push(column);
                assert!(data == if column == 1 { &first } else { &second });
                Ok(())
            })?;
            assert_eq!(columns, [1, 512]);
        }
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 0);
        Ok(())
    }
}
