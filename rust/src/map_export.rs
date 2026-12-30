//! Stream PNG scanlines in region order without allocating the entire world image.
use crate::{
    overlay::Overlay,
    selection::{Mask, Region, Selection},
    tiles::{Display, RegionQueue, Tiles, WIDTH},
    world::World,
    write_progress::WriteProgress,
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::{
    collections::BTreeMap,
    io::{Read, Seek, Write},
    path::Path,
    sync::{Mutex, mpsc},
};

const STRIP_BYTES: usize = 16 * 1024 * 1024;
const MAX_WIDTH: usize = STRIP_BYTES / (16 * 4);

/// Terrain sampling interval in blocks per output pixel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PngScale(usize);

impl PngScale {
    pub const FULL: Self = Self(1);
    pub const ALL: [Self; 5] = [Self::FULL, Self(2), Self(4), Self(8), Self(16)];

    pub fn blocks(self) -> usize {
        self.0
    }
    fn chunk(self) -> usize {
        16 / self.0
    }
    fn tile_row(self) -> usize {
        self.chunk() * (WIDTH / self.0) * 4
    }
}

impl std::str::FromStr for PngScale {
    type Err = &'static str;
    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let n = input.parse::<usize>().ok();
        Self::ALL
            .into_iter()
            .find(|s| Some(s.0) == n)
            .ok_or("expected 1, 2, 4, 8 or 16 blocks per pixel")
    }
}

/// Preflight uses the same geometry as the encoder, without allocating the
/// region schedule or reading the chunk payloads.
#[derive(Debug, Clone, Copy)]
pub struct PngBounds {
    left: i32,
    top: i32,
    width: usize,
    height: usize,
}

impl PngBounds {
    pub fn measure(world: &World, chosen: &Selection) -> Result<Self> {
        Self::collect(world, chosen, |_, _| {})
    }

    pub fn dimensions(self, scale: PngScale) -> (usize, usize) {
        (self.width * scale.chunk(), self.height * scale.chunk())
    }

    pub fn fits(self, scale: PngScale) -> bool {
        let (width, height) = self.dimensions(scale);
        width <= MAX_WIDTH && height <= i32::MAX as usize && width * height <= 1usize << 32
    }

    fn collect(
        world: &World,
        chosen: &Selection,
        mut visit: impl FnMut(Region, Mask),
    ) -> Result<Self> {
        let mut lo = (i32::MAX, i32::MAX);
        let mut hi = (i32::MIN, i32::MIN);
        let mut add = |r: Region, m: Mask, available: bool| {
            let Some((first, last)) = m.bounds() else {
                return;
            };
            if available {
                visit(r, m);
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
            for (&r, mask) in &chosen.regions {
                Region::new(r.0, r.1)?;
                add(r, **mask, world.regions.contains_key(&r));
            }
        }
        ensure!(hi.0 >= lo.0, "no chunks selected");
        Ok(Self {
            left: lo.0,
            top: lo.1,
            width: (hi.0 - lo.0 + 1) as usize,
            height: (hi.1 - lo.1 + 1) as usize,
        })
    }
}

struct Layout {
    bounds: PngBounds,
    scale: PngScale,
    rows: BTreeMap<i32, Vec<(Region, Mask)>>,
}
impl Layout {
    fn new(world: &World, chosen: &Selection, scale: PngScale) -> Result<Self> {
        let mut rows: BTreeMap<i32, Vec<(Region, Mask)>> = BTreeMap::new();
        let bounds = PngBounds::collect(world, chosen, |r, m| {
            rows.entry(r.1).or_default().push((r, m));
        })?;
        ensure!(
            bounds.fits(scale),
            "PNG exceeds 262144 pixels wide or 4 gigapixels. Export a smaller area or increase the blocks per pixel."
        );
        Ok(Self {
            bounds,
            scale,
            rows,
        })
    }
    // Copy each contiguous run in one operation per scanline, including
    // complete rows. The source starts at the first local chunk row in-band.
    fn copy(&self, out: &mut [u8], r: Region, mask: &Mask, start: usize, src: &[u8]) {
        let chunk = self.scale.chunk();
        let bytes = chunk * 4;
        let pitch = self.bounds.width * bytes;
        for (offset, tile_row) in src.chunks_exact(self.scale.tile_row()).enumerate() {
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
                let dx = (r.0 * 32 + x as i32 - self.bounds.left) as usize;
                for (line, row) in tile_row.chunks_exact(32 * bytes).enumerate() {
                    let dest = (offset * chunk + line) * pitch + dx * bytes;
                    out[dest..dest + len * bytes].copy_from_slice(&row[x * bytes..stop * bytes]);
                }
            }
        }
    }

    fn write(
        &self,
        mut write_strip: impl FnMut(&[u8]) -> Result<()> + Send,
        workers: &mut [Tiles],
        overlay: Option<&Overlay>,
        progress: &WriteProgress,
        scratch: &Path,
    ) -> Result<()> {
        let (width, height) = self.bounds.dimensions(self.scale);
        progress.layer("PNG", height)?;
        let pitch = width * 4;
        let mut encode = |pixels: &[u8], lines: usize| -> Result<()> {
            progress.check()?;
            write_strip(&pixels[..lines * pitch])?;
            progress.advance(lines);
            Ok(())
        };
        // Hand the same strip back after encoding. While it is in flight
        // Rayon can begin rendering the next region row. Neither
        // a slow disk nor an unusually wide selection can queue more strips.
        let (recycle, free) = mpsc::sync_channel(1);
        let render = |submit: &mut dyn FnMut(Vec<u8>, usize) -> Result<()>| {
            self.render(workers, overlay, progress, scratch, free, submit)
        };
        if self.rows.len() < 2
            || width * height < WIDTH * WIDTH
            || rayon::current_num_threads() == 1
        {
            return render(&mut |pixels, lines| {
                encode(&pixels, lines)?;
                recycle.send(pixels).context("PNG renderer stopped")
            });
        }
        std::thread::scope(|scope| {
            let (send, strips) = mpsc::sync_channel::<(Vec<u8>, usize)>(1);
            let writer =
                std::thread::Builder::new().spawn_scoped(scope, move || -> Result<()> {
                    for (pixels, lines) in strips {
                        encode(&pixels, lines)?;
                        if recycle.send(pixels).is_err() {
                            break;
                        }
                    }
                    Ok(())
                })?;
            let result = render(&mut |pixels, lines| {
                send.send((pixels, lines)).context("PNG encoder stopped")
            });
            drop(send);
            writer
                .join()
                .map_err(|_| anyhow::anyhow!("PNG encoder panicked"))??;
            result
        })
    }

    fn render(
        &self,
        workers: &mut [Tiles],
        overlay: Option<&Overlay>,
        progress: &WriteProgress,
        scratch: &Path,
        free: mpsc::Receiver<Vec<u8>>,
        submit: &mut dyn FnMut(Vec<u8>, usize) -> Result<()>,
    ) -> Result<()> {
        let chunk = self.scale.chunk();
        let tile_row = self.scale.tile_row();
        let row_bytes = self.bounds.width * chunk * chunk * 4;
        let strip_rows = (STRIP_BYTES / row_bytes).min(32).min(self.bounds.height);
        let mut first = Some(vec![0; strip_rows * row_bytes]);
        let mut acquire = move |clear: usize| -> Result<Vec<u8>> {
            if let Some(pixels) = first.take() {
                return Ok(pixels);
            }
            let mut pixels = free.recv().context("PNG encoder stopped")?;
            pixels[..clear].fill(0);
            Ok(pixels)
        };
        let mut top = self.bounds.top;
        let bottom = top + self.bounds.height as i32;
        let writes = Mutex::new(());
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
            // Complete, contiguous regions overwrite every pixel. A missing
            // column or a partial mask must leave transparent gaps instead.
            let covered = columns.len() * 32 == self.bounds.width
                && columns.iter().all(|(_, mask)| *mask == Mask::FULL);
            let mut strip = |rows| acquire(if covered { 0 } else { rows * row_bytes });
            // The first finished tile requests the recycled strip. Each
            // column has a fixed destination, including the slices in later
            // bands, so workers can deliver tiles in any order. Keep only
            // one tile per worker and reuse its buffer on cache hits.
            let mut pixels = None;
            let commit = Mutex::new(|i: usize, tile: &[u8]| -> Result<()> {
                progress.check()?;
                let out = match &mut pixels {
                    Some(buffer) => buffer,
                    None => pixels.insert(strip(rows.min(strip_rows))?),
                };
                let (r, mask) = &columns[i];
                let area = &tile[start * tile_row..(start + rows) * tile_row];
                let mut slices = area.chunks(strip_rows * tile_row);
                self.copy(out, *r, mask, start, slices.next().unwrap());
                for (index, (band, slice)) in pending.iter_mut().zip(slices).enumerate() {
                    let y = start + (index + 1) * strip_rows;
                    if (y..y + slice.len() / tile_row).any(|z| selected_columns(mask, z) != 0) {
                        band.store(i, slice)?;
                    }
                }
                Ok(())
            });
            let queue = RegionQueue::new(columns.len());
            let count = workers.len().min(columns.len());
            workers[..count].par_iter_mut().try_for_each(|tiles| {
                queue.drain(|i| {
                    let (r, mask) = &columns[i];
                    let tile =
                        tiles.export_tile(*r, mask, self.scale, overlay, progress, &writes)?;
                    let mut copy = commit.lock().unwrap_or_else(|err| err.into_inner());
                    copy(i, tile)
                })
            })?;
            let pixels = match pixels {
                Some(buffer) => buffer,
                None => strip(rows.min(strip_rows))?,
            };
            submit(pixels, rows.min(strip_rows) * chunk)?;
            for (index, mut band) in pending.into_iter().enumerate() {
                let offset = (index + 1) * strip_rows;
                let n = (rows - offset).min(strip_rows);
                let mut pixels = strip(n)?;
                band.read(n * tile_row, |column, slice| {
                    progress.check()?;
                    let (r, mask) = &columns[column];
                    self.copy(&mut pixels, *r, mask, start + offset, slice);
                    Ok(())
                })?;
                submit(pixels, n * chunk)?;
            }
            top += rows as i32;
        }
        Ok(())
    }
}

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
        size: usize,
        mut visit: impl FnMut(usize, &[u8]) -> Result<()>,
    ) -> Result<()> {
        self.data.rewind()?;
        let mut bytes = Vec::new();
        let mut pixels = vec![0; size];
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
    PngExport {
        display,
        overlay: overlay.as_ref(),
        scale: PngScale::FULL,
    }
    .save(world, selection, output, db, progress)
}

// The fast PNG compressor encodes zero runs very cheaply, but emits
// other bytes as literals. If more than a quarter of the sample differs
// from both neighbours, prefer string matches across rows. Check only
// the first strip to avoid holding extra pixels. Odd strides keep
// the sample from always landing on the same block in a chunk.
fn detailed_strip(rgba: &[u8], width: usize) -> bool {
    let (pixels, _) = rgba.as_chunks::<4>();
    let rows = pixels.len() / width;
    let mut changed = 0;
    let mut total = 0;
    for y in (1..rows).step_by((rows / 32) | 1) {
        for x in (1..width).step_by((width / 128) | 1) {
            let i = y * width + x;
            if pixels[i] != pixels[i - 1] && pixels[i] != pixels[i - width] {
                changed += 1;
            }
            total += 1;
        }
    }
    changed * 4 > total
}

fn png_writer<W: Write>(
    file: W,
    width: usize,
    height: usize,
    scale: PngScale,
    first_strip: &[u8],
) -> Result<png::Writer<W>> {
    let mut encoder = png::Encoder::new(file, width as u32, height as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    if scale == PngScale::FULL && !detailed_strip(first_strip, width) {
        encoder.set_compression(png::Compression::Fast);
    } else {
        // Scaled maps also have short repeating patterns across scanlines.
        encoder.set_deflate_compression(png::DeflateCompression::Level(1));
        encoder.set_filter(png::Filter::Up);
    }
    Ok(encoder.write_header()?)
}

pub struct PngExport<'a> {
    pub display: Display,
    pub overlay: Option<&'a Overlay>,
    pub scale: PngScale,
}

impl PngExport<'_> {
    pub fn save(
        self,
        world: &World,
        selection: &Selection,
        output: &Path,
        db: &Path,
        progress: &WriteProgress,
    ) -> Result<()> {
        self.save_with_script(world, selection, output, db, progress, None)
    }

    /// Delay approved script initialization until the output is staged
    /// and the selection has passed the encoder's size checks.
    pub fn save_with_script(
        self,
        world: &World,
        selection: &Selection,
        output: &Path,
        db: &Path,
        progress: &WriteProgress,
        script: Option<crate::groovy::Script<'_>>,
    ) -> Result<()> {
        let Self {
            display,
            overlay,
            scale,
        } = self;
        progress.save_file(output, |file| {
            let layout = Layout::new(world, selection, scale)?;
            let (width, height) = layout.bounds.dimensions(scale);
            let workers = layout
                .rows
                .values()
                .map(Vec::len)
                .max()
                .unwrap_or_default()
                .min(rayon::current_num_threads())
                .min(4);
            let mut workers = (0..workers)
                .map(|_| Tiles::for_rendering(world, db, display))
                .collect::<Result<Vec<_>>>()?;
            let scripted;
            let overlay = if let Some(script) = script {
                progress.check()?;
                scripted = overlay
                    .context("Expected a Script overlay")?
                    .clone()
                    .with_job_script(script, world, selection, &progress.groovy)?;
                Some(&scripted)
            } else {
                overlay
            };
            // Defer the header until the renderer hands us its first strip.
            // Keep the writer so IEND and flush errors reach save_file.
            let mut png = None;
            let mut start = Some((file, &mut png));
            let mut stream = None;
            layout.write(
                |pixels| {
                    if let Some((file, slot)) = start.take() {
                        let writer = slot.insert(png_writer(file, width, height, scale, pixels)?);
                        stream = Some(writer.stream_writer_with_size(128 * 1024)?);
                    }
                    stream
                        .as_mut()
                        .context("Missing PNG stream")?
                        .write_all(pixels)?;
                    Ok(())
                },
                &mut workers,
                overlay,
                progress,
                output.parent().unwrap_or_else(|| Path::new(".")),
            )?;
            stream.context("Missing PNG pixels")?.finish()?;
            png.context("Missing PNG header")?.finish()?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_or_vertical_runs_keep_the_fast_encoder() {
        let solid = [0x42, 0x65, 0x3a, 255];
        for width in [16, 512, 2048] {
            for horizontal in [true, false] {
                let mut pixels = solid.repeat(width * 16);
                let (rgba, remainder) = pixels.as_chunks_mut::<4>();
                assert!(remainder.is_empty());
                for (i, pixel) in rgba.iter_mut().enumerate() {
                    let axis = if horizontal { i / width } else { i % width };
                    if axis % 2 == 0 {
                        pixel.fill(0);
                    }
                }
                assert!(!detailed_strip(&pixels, width));
            }
        }
    }

    #[test]
    fn repeated_detail_compresses_across_rows_without_changing_pixels() -> Result<()> {
        const WIDTH: usize = 512;
        const HEIGHT: usize = 128;
        let mut pixels = Vec::new();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let v = ((x + 3 * y) % 16) as u8;
                pixels.extend_from_slice(&[v, 120 - v, v * 2, 255]);
            }
        }
        let strip = WIDTH * 4 * 16;
        assert!(detailed_strip(&pixels[..strip], WIDTH));
        let mut data = Vec::new();
        let mut png = png_writer(&mut data, WIDTH, HEIGHT, PngScale::FULL, &pixels[..strip])?;
        let mut stream = png.stream_writer_with_size(128 * 1024)?;
        for band in pixels.chunks(strip) {
            stream.write_all(band)?;
        }
        stream.finish()?;
        png.finish()?;
        assert!(data.len() < pixels.len() / 8);
        let mut reader = png::Decoder::new(std::io::Cursor::new(data)).read_info()?;
        let mut decoded = vec![0; pixels.len()];
        let info = reader.next_frame(&mut decoded)?;
        reader.finish()?;
        assert_eq!(info.buffer_size(), pixels.len());
        assert_eq!(decoded, pixels);
        Ok(())
    }

    #[test]
    fn encoder_errors_on_first_and_last_strip_abort_publication() -> Result<()> {
        use crate::{fixture, region::Writer};

        let dir = tempfile::tempdir()?;
        let regions = dir.path().join("region");
        std::fs::create_dir(&regions)?;
        let mut selection = Selection::default();
        // Two workers will need the strip again after the first submit.
        for r in (-1..=0).flat_map(|z| (-1..=1).map(move |x| Region(x, z))) {
            let mut writer = Writer::create(&regions.join(r.name()))?;
            writer.push(0, 1, &fixture::chunk(r.0 * 32, r.1 * 32, true)?)?;
            writer.finish()?;
            selection.regions.insert(r, Mask::FULL.into());
        }
        let world = World::open(dir.path())?;
        let layout = Layout::new(&world, &selection, PngScale::FULL)?;
        let dest = tempfile::tempdir()?;
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build()?;
        pool.install(|| -> Result<()> {
            let db = dir.path().join("cache");
            let mut workers = [
                Tiles::open_world(&world, &db, Display::default())?,
                Tiles::open_world(&world, &db, Display::default())?,
            ];
            let bytes = 3 * WIDTH * WIDTH * 4;
            for limit in [bytes - 1, 2 * bytes - 1] {
                // A short sink fails either while the renderer needs the
                // strip back or after it has handed off the final pixels.
                let mut sink = vec![0; limit];
                let mut bytes = sink.as_mut_slice();
                let progress = WriteProgress::default();
                let result = progress.save_file(&dest.path().join("map.png"), |_| {
                    layout.write(
                        |strip| Ok(bytes.write_all(strip)?),
                        &mut workers,
                        None,
                        &progress,
                        dest.path(),
                    )
                });
                let err = result.unwrap_err().downcast::<std::io::Error>()?;
                assert_eq!(err.kind(), std::io::ErrorKind::WriteZero);
                assert_eq!(std::fs::read_dir(dest.path())?.count(), 0);
            }
            Ok(())
        })
    }

    #[test]
    fn band_spill_round_trips_non_consecutive_columns_in_order() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let size = PngScale::FULL.tile_row() * 3;
        let first = (0..size)
            .map(|i| ((i * 73) ^ (i / 7)) as u8)
            .collect::<Vec<_>>();
        let second = vec![42; size];
        for limit in [1, SPOOL_BYTES] {
            let mut band = Band::new(dir.path(), limit);
            band.store(1, &first)?;
            band.store(512, &second)?;
            assert_eq!(band.data.is_rolled(), limit == 1);
            let mut columns = Vec::new();
            band.read(size, |column, data| {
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
