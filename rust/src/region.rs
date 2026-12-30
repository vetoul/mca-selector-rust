use crate::selection::{Mask, Region};
use anyhow::{Context, Result, bail, ensure};
use libdeflater::{CompressionLvl, Compressor, DecompressionError, Decompressor};
use std::{
    fs::File,
    io::{BufRead, Read, Seek, Write},
    path::{Path, PathBuf},
};

pub const SECTOR: usize = 4096;
pub(crate) const LIMIT: usize = 32 * 1024 * 1024;
pub const LAYERS: [&str; 3] = ["region", "poi", "entities"];

#[derive(Clone, Copy, Default, Debug)]
pub struct Entry {
    pub sector: u32,
    pub sectors: u8,
    read_ahead: u8,
    missing_padding: u16,
    pub timestamp: u32,
}

impl Entry {
    /// Java interprets the four timestamp bytes as a signed Unix time.
    /// Keep the original bits for byte-preserving copies and script exchange.
    pub(crate) fn epoch_seconds(self) -> i32 {
        self.timestamp as i32
    }

    fn stored_bytes(self) -> usize {
        usize::from(self.sectors) * SECTOR - usize::from(self.missing_padding)
    }
}

struct Header {
    mask: Mask,
    slots: Box<[Entry; 1024]>,
    order: Vec<u16>,
    packed: bool,
}

// At most one 256 KiB read-ahead buffer per open layer. Keep each
// record's planned length in the spare byte of its location entry.
const WINDOW_SECTORS: u8 = 64;

impl Header {
    /// Plan one forward read from any selected slot. A backwards pass over
    /// validated, disjoint ranges lets each slot share the end of its group.
    /// A caller can skip a slot or visit it out of order without changing
    /// which bytes a later read will return.
    fn plan_reads(&mut self, within: &Mask) -> usize {
        // A packed file fits the default windows already. Still size the
        // buffer to the actual run on small files and partial selections.
        if self.packed && self.order.len() >= usize::from(WINDOW_SECTORS) && *within == Mask::FULL {
            return usize::from(WINDOW_SECTORS) * SECTOR;
        }
        // Even a full location table can contain gaps between allocated
        // sectors. Read through short gaps to save a seek, but skip long ones.
        const MAX_GAP: u32 = 3;
        plan_windows(&mut self.slots, &self.order, within, MAX_GAP)
    }
}

/// Walk the actual access order backwards. Only a forward run can share
/// one buffered read, even if the next record is physically nearby.
fn plan_windows(slots: &mut [Entry; 1024], order: &[u16], within: &Mask, max_gap: u32) -> usize {
    let mut next = u32::MAX;
    let mut group_end = 0;
    let mut capacity = 1;
    for &i in order.iter().rev() {
        let i = usize::from(i);
        if !within.contains(i) {
            continue;
        }
        let slot = &mut slots[i];
        let end = slot.sector + u32::from(slot.sectors);
        if next < end || next > end + max_gap {
            group_end = end;
        }
        next = slot.sector;
        slot.read_ahead = (group_end - next).min(u32::from(WINDOW_SECTORS)) as u8;
        capacity = capacity.max(slot.read_ahead);
    }
    usize::from(capacity) * SECTOR
}

/// BufReader owns the buffer and handles seeks within it. Restrict the
/// next fill at the file boundary so a long group elsewhere in the file
/// doesn't cause every isolated record to read the full buffer.
struct WindowedFile {
    file: File,
    limit: usize,
    // Offset for the next OS read. BufReader accounts for unread bytes.
    #[cfg(windows)]
    offset: u64,
    #[cfg(windows)]
    seek_pending: bool,
}

impl Read for WindowedFile {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = buf.len().min(self.limit);
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileExt;
            // A successful positioned read also advances the Windows file
            // pointer. Sequential fills can then use the ordinary read path.
            let count = if self.seek_pending {
                let count = self.file.seek_read(&mut buf[..n], self.offset)?;
                if count != 0 {
                    self.seek_pending = false;
                }
                count
            } else {
                self.file.read(&mut buf[..n])?
            };
            self.offset += count as u64;
            Ok(count)
        }
        #[cfg(not(windows))]
        self.file.read(&mut buf[..n])
    }
}

impl Seek for WindowedFile {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        #[cfg(windows)]
        {
            use std::io::SeekFrom;
            let next = match pos {
                SeekFrom::Start(n) => Some(n),
                SeekFrom::Current(delta) => self.offset.checked_add_signed(delta),
                SeekFrom::End(_) => Some(self.file.seek(pos)?),
            };
            self.offset = next
                .filter(|&n| n <= i64::MAX as u64)
                .ok_or(std::io::ErrorKind::InvalidInput)?;
            self.seek_pending = true;
            Ok(self.offset)
        }
        #[cfg(not(windows))]
        self.file.seek(pos)
    }
}

// libdeflate 1.27 builds larger compound lookup tables for output spans
// of at least 8 KiB. They rarely pay off on small NBT documents. This is
// only an initial span, never a limit on which records we can read.
const COMPACT_OUTPUT: usize = 8 * 1024 - 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum OutputHint {
    #[default]
    Sector,
    Compact,
    Expanded,
}

impl OutputHint {
    fn from_size(size: usize) -> Self {
        if size <= SECTOR {
            Self::Sector
        } else if size <= COMPACT_OUTPUT {
            Self::Compact
        } else {
            Self::Expanded
        }
    }

    fn span(self, available: usize, initialized: usize) -> usize {
        // An initialized tail costs nothing to reuse. After a clear, don't
        // zero more than a sector for runs of very small records.
        match self {
            Self::Sector if initialized < SECTOR => available.min(SECTOR),
            Self::Sector | Self::Compact => available.min(COMPACT_OUTPUT),
            Self::Expanded => available,
        }
    }
}

#[derive(Default)]
struct Inflate {
    codec: Option<Decompressor>,
    // Keep the expansion history for compressed records up to 512 bytes
    // separate from the next 512 bytes. Neither predicts a large chunk.
    hints: [OutputHint; 2],
}

pub struct Reader {
    pub pos: Region,
    pub path: PathBuf,
    pub mask: Mask,
    pub slots: Box<[Entry; 1024]>,
    order: Vec<u16>,
    file: std::io::BufReader<WindowedFile>,
    cursor: u64,
    decoder: Inflate,
}

fn be(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

#[path = "region_index.rs"]
mod index;

#[derive(Clone, Copy)]
pub(crate) enum Timestamps<'a> {
    Preserve,
    ClearUnused,
    Set(&'a Mask, u32),
}

/// A validated location table and its original handle. Delay buffer planning
/// until the query knows which occupied slots still require payloads.
pub(crate) struct ScanFile {
    pos: Region,
    path: PathBuf,
    file: File,
    header: Header,
}

impl ScanFile {
    pub(crate) fn open(dir: &Path, pos: Region, sequential: bool) -> Result<Self> {
        let path = dir.join(pos.name());
        let (file, header) = Reader::read_header(&path, sequential)
            .with_context(|| format!("reading {}", path.display()))?;
        Ok(Self {
            pos,
            path,
            file,
            header,
        })
    }

    pub(crate) fn mask(&self) -> Mask {
        self.header.mask
    }

    pub(crate) fn slots(&self) -> &[Entry; 1024] {
        &self.header.slots
    }

    pub(crate) fn reader(mut self, within: &Mask) -> Reader {
        let capacity = self.header.plan_reads(within);
        self.into_reader(capacity)
    }

    /// Another layer dictates the visit order. Size the buffer for the
    /// contiguous runs in that order, including only records we have.
    pub(crate) fn reader_in_order(mut self, order: &[u16]) -> Reader {
        if order == self.header.order {
            return self.reader(&Mask::FULL);
        }
        let capacity = plan_windows(&mut self.header.slots, order, &self.header.mask, 0);
        self.into_reader(capacity)
    }

    fn into_reader(self, capacity: usize) -> Reader {
        let Self {
            pos,
            path,
            file,
            header,
        } = self;
        let cursor = (2 * SECTOR) as u64;
        let file = WindowedFile {
            file,
            limit: capacity,
            #[cfg(windows)]
            offset: cursor,
            #[cfg(windows)]
            seek_pending: false,
        };
        let Header {
            mask, slots, order, ..
        } = header;
        Reader {
            pos,
            path,
            mask,
            slots,
            order,
            file: std::io::BufReader::with_capacity(capacity, file),
            cursor,
            decoder: Inflate::default(),
        }
    }
}

impl Reader {
    pub fn open(dir: &Path, pos: Region) -> Result<Self> {
        Self::open_for_scan(dir, pos, &Mask::FULL, false)
    }

    pub(crate) fn open_slot(dir: &Path, pos: Region, index: usize) -> Result<Self> {
        ensure!(index < 1024, "slot out of range");
        let mut one = Mask::default();
        one.set(index, true);
        Self::open_for_scan(dir, pos, &one, false)
    }

    /// `within` sizes read-ahead only. Validate the entire location table
    /// even if the caller plans to read just one record.
    pub(crate) fn open_for_scan(
        dir: &Path,
        pos: Region,
        within: &Mask,
        sequential: bool,
    ) -> Result<Self> {
        Ok(ScanFile::open(dir, pos, sequential)?.reader(within))
    }

    fn read_header(path: &Path, sequential: bool) -> Result<(File, Header)> {
        let mut options = File::options();
        #[cfg(windows)]
        if sequential {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_SEQUENTIAL_SCAN;
            options.custom_flags(FILE_FLAG_SEQUENTIAL_SCAN);
        }
        #[cfg(not(windows))]
        let _ = sequential;
        let mut file = options.read(true).open(path)?;
        let header = Self::header(&mut file)?;
        Ok((file, header))
    }

    /// Read back a freshly sealed region without reopening it by path.
    pub(crate) fn verify_staged(file: &mut File) -> Result<Mask> {
        file.rewind()?;
        Ok(Self::header(file)?.mask)
    }

    // Both readers require the location and timestamp sectors, even when
    // the map needs only locations. Keep the same error if the file shrinks
    // between the length check and the read.
    fn read_header_bytes(file: &mut File, bytes: &mut [u8]) -> Result<u64> {
        let size = file.metadata()?.len();
        ensure!(size >= (2 * SECTOR) as u64, "truncated region header");
        if let Err(err) = file.read_exact(bytes) {
            if err.kind() == std::io::ErrorKind::UnexpectedEof {
                return Err(err).context("truncated region header");
            }
            return Err(err.into());
        }
        Ok(size)
    }

    fn header(file: &mut File) -> Result<Header> {
        let mut header = [0; SECTOR * 2];
        let size = Self::read_header_bytes(file, &mut header)?;
        Self::parse_header(file, size, &header)
    }

    fn parse_header(file: &mut File, size: u64, header: &[u8; 2 * SECTOR]) -> Result<Header> {
        let mut slots = Box::new([Entry::default(); 1024]);
        let mut order = Vec::with_capacity(1024);
        let mut mask = Mask::default();
        let mut allocated = 2u64;
        let mut previous_end = 2;
        let mut ordered = true;
        for (i, slot) in slots.iter_mut().enumerate() {
            let loc = be(&header[4 * i..]);
            if loc == 0 {
                continue;
            }
            let start = loc >> 8;
            let count = loc as u8;
            let end = start + count as u32;
            ensure!(
                start >= 2 && count > 0 && u64::from(end) <= size.div_ceil(SECTOR as u64),
                "invalid sector range in slot {i}"
            );
            *slot = Entry {
                sector: start,
                sectors: count,
                read_ahead: WINDOW_SECTORS,
                missing_padding: 0,
                timestamp: be(&header[SECTOR + 4 * i..]),
            };
            ordered &= start >= previous_end;
            previous_end = end;
            order.push(i as u16);
            mask.set(i, true);
            allocated += u64::from(count);
        }
        // In slot order, each range starting after the preceding range
        // proves disjointness. Rewritten files can be out of order, so
        // sort those by sector and check all neighbors before reading.
        if !ordered {
            order.sort_unstable_by_key(|&i| slots[i as usize].sector);
            ensure!(
                order.windows(2).all(|p| {
                    let prev = slots[p[0] as usize];
                    prev.sector + u32::from(prev.sectors) <= slots[p[1] as usize].sector
                }),
                "overlapping chunk sectors"
            );
        }
        // Some third-party writers omit zero padding after the last
        // compressed stream. Accept only a complete length-prefixed record
        // and only when the last allocated sector actually begins in the file.
        if let Some(&last) = order.last() {
            let entry = slots[last as usize];
            let start = u64::from(entry.sector) * SECTOR as u64;
            let end = start + u64::from(entry.sectors) * SECTOR as u64;
            if end > size {
                slots[last as usize].missing_padding = (end - size) as u16;
                file.seek(std::io::SeekFrom::Start(start))?;
                let mut prefix = [0u8; 5];
                file.read_exact(&mut prefix)
                    .context("truncated final record prefix")?;
                let n = u64::from(be(&prefix));
                ensure!(
                    n > 0 && n + 4 <= size - start,
                    "truncated final record at slot {last}"
                );
                file.seek(std::io::SeekFrom::Start(2 * SECTOR as u64))?;
            }
        }
        // Every range is inside the file and disjoint. The count therefore
        // proves coverage even if the slot order is completely scrambled.
        let packed = allocated == size.div_ceil(SECTOR as u64);
        Ok(Header {
            mask,
            slots,
            order,
            packed,
        })
    }

    /// A detached list (at most 2 KiB) lets callers decode with the same
    /// mutable reader. Results must be indexed by logical slot.
    pub(crate) fn selected_slots(&self, within: Mask) -> Vec<u16> {
        let mut order = self.order.clone();
        if within != self.mask && within != Mask::FULL {
            order.retain(|&i| within.contains(usize::from(i)));
        }
        order
    }

    pub(crate) fn scan_order(&self, within: Mask) -> impl Iterator<Item = usize> + use<> {
        self.selected_slots(within).into_iter().map(usize::from)
    }

    /// Use the densest layer's disk order, then visit any orphan records.
    pub(crate) fn layer_order(&self, additional: Mask) -> Vec<u16> {
        let mut order = self.order.clone();
        order.extend(additional.indices().map(|i| i as u16));
        order
    }

    /// Other layers may be laid out in an unrelated order. Do not read
    /// through intervening records when they will be visited much later.
    pub(crate) fn plan_layer_reads(&mut self, order: &[u16]) {
        if order != self.order {
            plan_windows(&mut self.slots, order, &self.mask, 0);
        }
    }

    pub fn external(&self, i: usize) -> PathBuf {
        let (x, z) = self.pos.chunk(i);
        self.path.with_file_name(format!("c.{x}.{z}.mcc"))
    }
    fn position_record(&mut self, i: usize) -> Result<usize> {
        let slot = *self.slots.get(i).context("slot out of range")?;
        ensure!(slot.sectors > 0, "empty slot {i}");
        let offset = slot.sector as u64 * SECTOR as u64;
        if offset != self.cursor {
            self.file
                .seek_relative(offset as i64 - self.cursor as i64)?;
        }
        self.cursor = offset;
        // Large records can bypass the buffer and read directly into the
        // caller's storage. Never split those reads at the window size.
        self.file.get_mut().limit = usize::from(slot.read_ahead.max(slot.sectors)) * SECTOR;
        Ok(slot.stored_bytes())
    }

    /// Inspect the codec without copying the sector padding or inflating NBT.
    /// Leave a buffered record in place in case another predicate needs it.
    pub(crate) fn compression(&mut self, i: usize) -> Result<u8> {
        self.position_record(i)?;
        if self.file.fill_buf()?.len() >= 5 {
            return self.record_header(i, self.file.buffer());
        }
        // A short underlying read can split the prefix across fills.
        let mut header = [0; 5];
        self.file.read_exact(&mut header)?;
        self.cursor += 5;
        self.record_header(i, &header)
    }

    /// Reads the record with all available padding, preserving payload bytes on copies.
    pub fn raw(&mut self, i: usize, buf: &mut Vec<u8>) -> Result<u8> {
        buf.resize(self.position_record(i)?, 0);
        self.file.read_exact(buf)?;
        self.cursor += buf.len() as u64;
        self.record_header(i, buf)
    }
    fn record_header(&self, i: usize, buf: &[u8]) -> Result<u8> {
        ensure!(buf.len() >= 5, "truncated record header at slot {i}");
        let length = be(buf) as usize;
        ensure!(
            length > 0 && length <= self.slots[i].stored_bytes().saturating_sub(4),
            "invalid payload length in {} slot {i}",
            self.path.display()
        );
        let method = buf[4];
        ensure!(
            matches!(method & 127, 1..=4),
            "unknown compression {method} in slot {i}"
        );
        if method & 128 != 0 {
            let external = self.external(i);
            ensure!(
                length == 1 && external.is_file(),
                "invalid external chunk at slot {i} in {}",
                external.display()
            );
        }
        Ok(method)
    }
    /// All declared sectors are disjoint and in range after header validation.
    /// Empty slots cost no space. Reject gaps and trailing sectors that
    /// could carry deleted records into a different save.
    pub(crate) fn fully_allocated(&self) -> Result<bool> {
        Ok(self.file.get_ref().file.metadata()?.len() == self.allocated_len())
    }

    fn allocated_len(&self) -> u64 {
        let sectors = self
            .slots
            .iter()
            .map(|slot| u64::from(slot.sectors))
            .sum::<u64>();
        (sectors + 2) * SECTOR as u64
    }

    pub(crate) fn copy_intact(
        self,
        dst: &Path,
        progress: &crate::write_progress::WriteProgress,
    ) -> Result<File> {
        self.copy_preserving_layout(dst, progress, Timestamps::Preserve)
    }

    /// Copy in disk order, validating record prefixes and external files.
    /// A timestamp edit touches only four bytes per selected, occupied slot.
    pub(crate) fn copy_preserving_layout(
        mut self,
        dst: &Path,
        progress: &crate::write_progress::WriteProgress,
        timestamps: Timestamps<'_>,
    ) -> Result<File> {
        let meta = self.file.get_ref().file.metadata()?;
        if matches!(timestamps, Timestamps::ClearUnused) {
            ensure!(
                meta.len() == self.allocated_len(),
                "Region length changed before import"
            );
        }
        let mut slots = self.order.iter().copied().map(usize::from).peekable();
        self.file.get_mut().limit = usize::MAX;
        self.file.rewind()?;
        let mut target = File::options()
            .create_new(true)
            .read(matches!(timestamps, Timestamps::Set(..)))
            .write(true)
            .open(dst.join(self.pos.name()))?;
        // A multiple of SECTOR keeps each five-byte prefix inside a single read.
        let mut bytes = vec![0u8; 64 * SECTOR];
        let mut offset = 0;
        while offset < meta.len() {
            progress.check()?;
            let count = (meta.len() - offset).min(bytes.len() as u64) as usize;
            self.file.read_exact(&mut bytes[..count])?;
            if offset == 0 {
                for (index, entry) in self.slots.iter().enumerate() {
                    let loc = (entry.sector << 8) | u32::from(entry.sectors);
                    ensure!(
                        be(&bytes[index * 4..]) == loc,
                        "Region header changed during copy"
                    );
                    if loc == 0 && matches!(timestamps, Timestamps::ClearUnused) {
                        let start = SECTOR + index * 4;
                        bytes[start..start + 4].fill(0);
                    }
                }
                if let Timestamps::Set(selected, stamp) = timestamps {
                    for i in self.mask.intersect(*selected).indices() {
                        let start = SECTOR + i * 4;
                        bytes[start..start + 4].copy_from_slice(&stamp.to_be_bytes());
                    }
                }
            }
            let end = offset + count as u64;
            while let Some(&i) = slots.peek() {
                let start = u64::from(self.slots[i].sector) * SECTOR as u64;
                if start >= end {
                    break;
                }
                let record = &bytes[(start - offset) as usize..count];
                ensure!(record.len() >= 5, "Truncated record header");
                if self.record_header(i, record)? & 128 != 0 {
                    let external = self.external(i);
                    crate::copy_file::external(
                        &external,
                        &dst.join(external.file_name().context("Invalid external path")?),
                        progress,
                    )?;
                }
                slots.next();
            }
            target.write_all(&bytes[..count])?;
            offset = end;
        }
        let after = self.file.get_ref().file.metadata()?;
        ensure!(
            slots.next().is_none()
                && after.len() == meta.len()
                && after.modified()? == meta.modified()?,
            "Region changed during copy"
        );
        if let Timestamps::Set(selected, stamp) = timestamps {
            target.rewind()?;
            let staged = Self::header(&mut target)?;
            ensure!(
                staged.mask == self.mask
                    && self.mask.indices().all(|i| {
                        let value = if selected.contains(i) {
                            stamp
                        } else {
                            self.slots[i].timestamp
                        };
                        staged.slots[i].timestamp == value
                    }),
                "Timestamp output failed verification"
            );
        }
        Ok(target)
    }
    /// Edit paths also need the original record in `buf` for a no-op edit.
    pub fn decode(&mut self, i: usize, buf: &mut Vec<u8>, out: &mut Vec<u8>) -> Result<u8> {
        let method = self.raw(i, buf)?;
        let (_, bytes) = self.decode_raw(i, method, buf, out)?;
        let len = bytes.len();
        out.truncate(len);
        Ok(method)
    }
    /// Read-only calls can borrow plain NBT from the current window or a
    /// split record. Compressed data lives in the initialized output buffer.
    pub(crate) fn decode_view<'a>(
        &'a mut self,
        i: usize,
        buf: &'a mut Vec<u8>,
        out: &'a mut Vec<u8>,
    ) -> Result<(u8, &'a [u8])> {
        self.scan_payload(i, buf, out, |body, _| body)
    }

    /// Some consumers need the result in their own buffer. The renderer
    /// keeps it after the reader advances, and mixed filters can reuse buf
    /// for entity records while still parsing the terrain.
    pub(crate) fn decode_into<'a>(
        &mut self,
        i: usize,
        buf: &mut Vec<u8>,
        out: &'a mut Vec<u8>,
    ) -> Result<(u8, &'a [u8])> {
        self.scan_payload(i, buf, out, |body, dst| {
            dst.clear();
            dst.extend_from_slice(body);
            dst
        })
    }

    // Only inline, uncompressed records can borrow from the source. The
    // callback either passes the slice through or copies it into out.
    fn scan_payload<'src, 'out>(
        &'src mut self,
        i: usize,
        buf: &'src mut Vec<u8>,
        out: &'out mut Vec<u8>,
        plain: impl FnOnce(&'src [u8], &'out mut Vec<u8>) -> &'out [u8],
    ) -> Result<(u8, &'out [u8])> {
        let size = self.position_record(i)?;
        if size <= self.file.capacity() && self.file.fill_buf()?.len() >= size {
            let record = &self.file.buffer()[..size];
            let method = self.record_header(i, record)?;
            let end = 4 + be(record) as usize;
            if method == 3 {
                // Leave the cursor at the record start. position_record uses
                // seek_relative on the next call, including for a reread.
                return Ok((method, plain(&self.file.buffer()[5..end], out)));
            }
            if method & 128 == 0 {
                let result = Self::decode_body(&mut self.decoder, i, method, &record[5..end], out);
                self.file.consume(size);
                self.cursor += size as u64;
                return result;
            }
            self.file.consume(size);
            self.cursor += size as u64;
            return self.decode_external(i, method, out);
        }
        let method = self.raw(i, buf)?;
        if method == 3 {
            return Ok((method, plain(&buf[5..4 + be(buf) as usize], out)));
        }
        self.decode_raw(i, method, buf, out)
    }

    fn decode_raw<'a>(
        &mut self,
        i: usize,
        method: u8,
        buf: &[u8],
        out: &'a mut Vec<u8>,
    ) -> Result<(u8, &'a [u8])> {
        if method & 128 != 0 {
            return self.decode_external(i, method, out);
        }
        let body = &buf[5..4 + be(buf) as usize];
        Self::decode_body(&mut self.decoder, i, method, body, out)
    }

    fn decode_external<'a>(
        &mut self,
        i: usize,
        method: u8,
        out: &'a mut Vec<u8>,
    ) -> Result<(u8, &'a [u8])> {
        let path = self.external(i);
        let location = || format!("reading {}", path.display());
        let file = File::open(&path).with_context(location)?;
        let len = file.metadata().with_context(location)?.len();
        let limit = LIMIT as u64;
        ensure!(
            len <= limit,
            "oversized external record in {}",
            path.display()
        );

        // Plain MCC data can go straight into the caller's buffer. Reserve
        // room for one extra byte so a file growing past the limit between
        // the metadata check and EOF is still detected.
        let mut compressed = Vec::new();
        let data = if method == 0x83 {
            &mut *out
        } else {
            &mut compressed
        };
        data.clear();
        data.try_reserve_exact(len as usize + 1)
            .with_context(location)?;
        file.take(limit + 1)
            .read_to_end(data)
            .with_context(location)?;
        ensure!(
            data.len() <= LIMIT,
            "oversized external record in {}",
            path.display()
        );
        if method == 0x83 {
            return Ok((method, out));
        }
        Self::decode_body(&mut self.decoder, i, method, &compressed, out).with_context(location)
    }

    fn decode_body<'a>(
        decoder: &mut Inflate,
        i: usize,
        method: u8,
        body: &[u8],
        out: &'a mut Vec<u8>,
    ) -> Result<(u8, &'a [u8])> {
        match method & 127 {
            1 | 2 => {
                let codec = decoder.codec.get_or_insert_with(Decompressor::new);
                // The streaming renderer clears its buffer between chunks.
                // Reuse the allocation to avoid repeated partial inflates, but
                // bound zero-filling after an unusually large external record.
                let available = out
                    .len()
                    .max(out.capacity().min(128 * 1024))
                    .clamp(1024, LIMIT);
                let hint = match body.len() {
                    ..=512 => Some(&mut decoder.hints[0]),
                    513..=1024 => Some(&mut decoder.hints[1]),
                    _ => None,
                };
                let mut size = hint
                    .as_deref()
                    .map_or(available, |h| h.span(available, out.len()));
                loop {
                    if out.len() < size {
                        out.resize(size, 0);
                    }
                    let dest = &mut out[..size];
                    let result = if method & 127 == 1 {
                        codec.gzip_decompress(body, dest)
                    } else {
                        codec.zlib_decompress(body, dest)
                    };
                    match result {
                        Ok(n) => {
                            if let Some(hint) = hint {
                                *hint = OutputHint::from_size(n);
                            }
                            return Ok((method, &out[..n]));
                        }
                        Err(DecompressionError::InsufficientSpace) if size < LIMIT => {
                            // Retry with the whole reusable span before growing it.
                            size = if size < available {
                                available
                            } else {
                                (size * 2).min(LIMIT)
                            };
                        }
                        Err(e) => bail!("decompression failed in slot {i}: {e:?}"),
                    }
                }
            }
            3 => {
                out.clear();
                out.extend_from_slice(body);
            }
            4 => {
                out.clear();
                decode_lz4(body, out)?;
            }
            _ => unreachable!(),
        }
        ensure!(out.len() <= LIMIT, "decompressed NBT exceeds 32 MiB");
        Ok((method, out))
    }
}

// Java LZ4BlockOutputStream uses little-endian lengths and a seeded xxHash.
fn decode_lz4(mut input: &[u8], out: &mut Vec<u8>) -> Result<()> {
    while input.len() >= 21 {
        ensure!(&input[..8] == b"LZ4Block", "missing LZ4Block signature");
        let le = |i| u32::from_le_bytes(input[i..i + 4].try_into().unwrap());
        let (token, size, len, hash) = (input[8], le(9) as usize, le(13) as usize, le(17));
        input = &input[21..];
        if size == 0 && len == 0 {
            ensure!(hash == 0 && input.is_empty(), "invalid LZ4 terminator");
            return Ok(());
        }
        ensure!(
            len > 0
                && size > 0
                && size <= input.len()
                && len <= 1 << (10 + (token & 15))
                && out.len() + len <= LIMIT,
            "invalid LZ4 size"
        );
        let start = out.len();
        match token & 240 {
            16 if size == len => out.extend_from_slice(&input[..size]),
            32 => {
                out.resize(start + len, 0);
                ensure!(
                    lz4_flex::block::decompress_into(&input[..size], &mut out[start..])? == len,
                    "LZ4 length mismatch"
                );
            }
            _ => bail!("invalid LZ4 encoding"),
        }
        let checksum = twox_hash::XxHash32::oneshot(0x9747b28c, &out[start..]);
        ensure!(
            checksum == hash || checksum & 0x0fff_ffff == hash,
            "bad LZ4 checksum"
        );
        input = &input[size..];
    }
    bail!("truncated LZ4 stream")
}

/// Output is written only in a private staging directory.
pub struct Writer {
    compressor: Option<Compressor>,
    file: std::io::BufWriter<File>,
    header: Box<[u8; 8192]>,
    next: u32,
}
impl Writer {
    pub fn create(path: &Path) -> Result<Self> {
        let handle = File::options()
            .create_new(true)
            .read(true)
            .write(true)
            .open(path)?;
        let mut file = std::io::BufWriter::with_capacity(256 * 1024, handle);
        file.write_all(&[0; 8192])?;
        Ok(Self {
            file,
            compressor: None,
            header: Box::new([0; 8192]),
            next: 2,
        })
    }
    /// Lazily allocate one compressor per active region. Copy-only jobs keep
    /// their original compressed bytes without allocating a compressor.
    pub(crate) fn encode(&mut self, raw: &mut Vec<u8>, nbt: &[u8], method: u8) -> Result<()> {
        encode_into(&mut self.compressor, raw, nbt, method)
    }
    pub fn push(&mut self, i: usize, timestamp: u32, raw: &[u8]) -> Result<()> {
        let count = raw.len().div_ceil(SECTOR);
        ensure!(
            (1..=255).contains(&count) && self.next < 1 << 24 && be(&self.header[4 * i..]) == 0,
            "invalid region write"
        );
        let loc = (self.next << 8) | count as u32;
        self.header[4 * i..4 * i + 4].copy_from_slice(&loc.to_be_bytes());
        self.header[SECTOR + 4 * i..SECTOR + 4 * i + 4].copy_from_slice(&timestamp.to_be_bytes());
        self.file.write_all(raw)?;
        self.file
            .write_all(&[0; SECTOR][..count * SECTOR - raw.len()])?;
        self.next += count as u32;
        Ok(())
    }
    pub fn finish(self) -> Result<()> {
        self.seal()?.sync_all()?;
        Ok(())
    }

    /// Complete all writes, handing responsibility for the final sync to the caller.
    pub(crate) fn seal(self) -> Result<File> {
        let (mut file, pending) = self.file.into_parts();
        let mut pending = pending.context("Region writer panicked")?;
        // When the whole region is still buffered, patch the placeholder
        // before the first write. Larger regions already spilled the header.
        if pending.len() / SECTOR == self.next as usize {
            pending[..self.header.len()].copy_from_slice(self.header.as_ref());
            file.write_all(&pending)?;
        } else {
            file.write_all(&pending)?;
            file.rewind()?;
            file.write_all(self.header.as_ref())?;
        }
        Ok(file)
    }
}

pub fn encode(nbt: &[u8]) -> Result<Vec<u8>> {
    encode_as(nbt, 2)
}

/// Returns the length, compression byte and body. External records are split
/// into an MCA stub and an MCC body by the staging writer.
pub fn encode_as(nbt: &[u8], method: u8) -> Result<Vec<u8>> {
    let mut raw = Vec::new();
    encode_into(&mut None, &mut raw, nbt, method)?;
    Ok(raw)
}

fn encode_into(
    encoder: &mut Option<Compressor>,
    raw: &mut Vec<u8>,
    nbt: &[u8],
    method: u8,
) -> Result<()> {
    ensure!(nbt.len() <= LIMIT, "edited NBT exceeds 32 MiB");
    raw.clear();
    raw.extend_from_slice(&[0, 0, 0, 0, method]);
    match method & 127 {
        codec @ (1 | 2) => {
            let deflate = encoder.get_or_insert_with(|| {
                // Level 0 emits uncompressed blocks.
                Compressor::new(CompressionLvl::new(1).expect("libdeflate level 1"))
            });
            let len = if codec == 1 {
                raw.resize(5 + deflate.gzip_compress_bound(nbt.len()), 0);
                deflate.gzip_compress(nbt, &mut raw[5..])?
            } else {
                raw.resize(5 + deflate.zlib_compress_bound(nbt.len()), 0);
                deflate.zlib_compress(nbt, &mut raw[5..])?
            };
            raw.truncate(5 + len);
        }
        3 => raw.extend_from_slice(nbt),
        4 => {
            for block in nbt.chunks(65536) {
                let packed = lz4_flex::block::compress(block);
                let (token, body) = if packed.len() < block.len() {
                    (0x26, packed.as_slice())
                } else {
                    (0x16, block)
                };
                let hash = twox_hash::XxHash32::oneshot(0x9747b28c, block) & 0x0fff_ffff;
                raw.extend_from_slice(b"LZ4Block");
                raw.push(token);
                raw.extend_from_slice(&(body.len() as u32).to_le_bytes());
                raw.extend_from_slice(&(block.len() as u32).to_le_bytes());
                raw.extend_from_slice(&hash.to_le_bytes());
                raw.extend_from_slice(body);
            }
            raw.extend_from_slice(b"LZ4Block");
            raw.push(0x16);
            raw.extend_from_slice(&[0; 12]);
        }
        _ => bail!("unsupported compression {method}"),
    };
    ensure!(raw.len() - 5 <= LIMIT, "compressed record exceeds 32 MiB");
    let length = (raw.len() - 4) as u32;
    raw[..4].copy_from_slice(&length.to_be_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealing_preserves_headers_and_padding_across_buffer_boundaries() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        for (index, sizes) in [
            &[][..],
            &[1],
            &[1, 60],
            &[1, 61],
            &[1, 62],
            &[62, 1],
            &[64],
            &[1, 65, 3],
            &[255, 2],
        ]
        .into_iter()
        .enumerate()
        {
            let path = tmp.path().join(format!("r.{index}.0.mca"));
            let mut writer = Writer::create(&path)?;
            let mut expected = vec![0; 2 * SECTOR];
            let mut mask = Mask::default();
            for (n, &sectors) in sizes.iter().enumerate() {
                let slot = [1023, 0, 307][n];
                mask.set(slot, true);
                let start = expected.len();
                let location = ((start / SECTOR) << 8) | sectors;
                let stamp = 0xfedc_ba98 - n as u32;
                let raw = encode_as(&vec![n as u8 + 1; sectors * SECTOR - 23], 3)?;
                writer.push(slot, stamp, &raw)?;
                let offset = 4 * slot;
                expected[offset..offset + 4].copy_from_slice(&(location as u32).to_be_bytes());
                expected[SECTOR + offset..SECTOR + offset + 4]
                    .copy_from_slice(&stamp.to_be_bytes());
                expected.extend_from_slice(&raw);
                expected.resize(start + sectors * SECTOR, 0);
            }
            let mut file = writer.seal()?;
            assert_eq!(Reader::verify_staged(&mut file)?, mask);
            file.sync_all()?;
            drop(file);
            ensure!(std::fs::read(path)? == expected, "sector counts {sizes:?}");
        }
        Ok(())
    }

    #[test]
    fn accept_missing_final_padding_but_never_supply_payload_bytes() -> Result<()> {
        use crate::write_progress::WriteProgress;
        let temp = tempfile::tempdir()?;
        let src = temp.path().join("r.0.0.mca");
        let dst = tempfile::tempdir()?;
        for sectors in [0, 1, 65] {
            let body = vec![67u8; sectors * SECTOR + 181];
            let raw = encode_as(&body, 3)?;
            let mut writer = Writer::create(&src)?;
            writer.push(921, 100, &encode_as(&[6; 14], 3)?)?;
            writer.push(0, 101, &raw)?;
            writer.finish()?;
            let data = std::fs::read(&src)?;
            let start = 3 * SECTOR;
            let end = start + raw.len();
            for n in [start, start + 1, start + 4, end - 1] {
                std::fs::write(&src, &data[..n])?;
                assert!(
                    Reader::open(temp.path(), Region(0, 0)).is_err(),
                    "accepted {n} of {end}"
                );
            }
            for n in [end, end + 101, data.len()] {
                std::fs::write(&src, &data[..n])?;
                let mut reader = Reader::open(temp.path(), Region(0, 0))?;
                let mut scratch = vec![];
                let mut out = vec![];
                for slot in [0, 921, 0] {
                    let (_, decoded) = reader.decode_view(slot, &mut scratch, &mut out)?;
                    assert_eq!(decoded, if slot == 0 { body.as_slice() } else { &[6; 14] });
                }
                reader.decode(0, &mut scratch, &mut out)?;
                assert_eq!(out, body);
                assert_eq!(&scratch, &data[start..n]);
                let replica = reader.copy_intact(dst.path(), &WriteProgress::default())?;
                drop(replica);
                let copied = dst.path().join("r.0.0.mca");
                assert_eq!(std::fs::read(&copied)?, &data[..n]);
                std::fs::remove_file(copied)?;
            }
            std::fs::remove_file(&src)?;
        }
        Ok(())
    }
    #[test]
    fn cleared_decode_buffers_bound_reinitialization_after_large_chunks() -> Result<()> {
        let mut decoder = Inflate::default();
        let mut out = Vec::new();
        for method in [1, 2] {
            for (len, initialized) in [
                (1024 * 1024, 1024 * 1024),
                (13, SECTOR),
                (90_000, 128 * 1024),
                (180_000, 256 * 1024),
                (7, 128 * 1024),
                (5, SECTOR),
            ] {
                let expected = vec![len as u8; len];
                let raw = encode_as(&expected, method)?;
                out.clear();
                let (_, decoded) =
                    Reader::decode_body(&mut decoder, 0, method, &raw[5..], &mut out)?;
                assert_eq!(decoded, expected);
                assert_eq!(out.len(), initialized);
            }
        }
        Ok(())
    }

    #[test]
    fn short_streams_adapt_after_a_large_expansion() -> Result<()> {
        for method in [1, 2] {
            let mut decoder = Inflate::default();
            let mut out = vec![0; 16 * SECTOR];
            for (length, expanded) in [(7, false), (16384, true), (16384, true), (12, false)] {
                let expected = vec![length as u8; length];
                let raw = encode_as(&expected, method)?;
                assert!(raw.len() - 5 <= 512);
                let (_, bytes) = Reader::decode_body(&mut decoder, 0, method, &raw[5..], &mut out)?;
                assert_eq!(bytes, expected);
                assert_eq!(out.len(), 16 * SECTOR);
                assert_eq!(decoder.hints[0] == OutputHint::Expanded, expanded);
            }
        }
        Ok(())
    }

    #[test]
    fn inflate_hints_follow_each_input_size_and_only_successful_reads() -> Result<()> {
        for method in [1, 2] {
            let mut decoder = Inflate::default();
            let mut out = vec![0; COMPACT_OUTPUT + 1];
            for (band, n, expected) in [
                (0, SECTOR, OutputHint::Sector),
                (1, SECTOR + 1, OutputHint::Compact),
                (0, COMPACT_OUTPUT + 1, OutputHint::Expanded),
                (1, COMPACT_OUTPUT, OutputHint::Compact),
                (0, SECTOR - 1, OutputHint::Sector),
                (1, COMPACT_OUTPUT + 2, OutputHint::Expanded),
                (1, SECTOR, OutputHint::Sector),
            ] {
                let mut data = vec![42; n];
                if band == 1 {
                    let mut state = 17u32;
                    for byte in &mut data[..640] {
                        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                        *byte = (state >> 24) as u8;
                    }
                }
                let mut raw = encode_as(&data, method)?;
                assert_eq!(usize::from(raw.len() - 5 > 512), band);
                assert!(raw.len() - 5 <= 1024);
                let checksum = raw.len() - if method == 1 { 8 } else { 4 };
                let previous = decoder.hints;
                let previous_capacity = out.capacity();
                raw[checksum] ^= 1;
                assert!(Reader::decode_body(&mut decoder, 0, method, &raw[5..], &mut out).is_err());
                assert_eq!(decoder.hints, previous);
                raw[checksum] ^= 1;
                let (_, actual) =
                    Reader::decode_body(&mut decoder, 0, method, &raw[5..], &mut out)?;
                assert_eq!(actual, data);
                assert_eq!(decoder.hints[band], expected);
                assert_eq!(decoder.hints[1 - band], previous[1 - band]);
                if n <= previous_capacity {
                    assert_eq!(out.capacity(), previous_capacity);
                }
                out.clear();
                let (_, second) =
                    Reader::decode_body(&mut decoder, 1, method, &raw[5..], &mut out)?;
                assert_eq!(second, data);
                if expected != OutputHint::Expanded {
                    assert_eq!(out.len(), if n <= SECTOR { SECTOR } else { COMPACT_OUTPUT });
                }
            }
        }
        Ok(())
    }

    #[test]
    fn inflate_retries_enforce_size_and_checksum_before_reuse() -> Result<()> {
        let mut decoder = Inflate::default();
        let mut out = Vec::new();
        // Build the two streams without allocating another full output buffer.
        for extra in [0, 1] {
            let mut encoder =
                flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
            std::io::copy(
                &mut std::io::repeat(42).take((LIMIT + extra) as u64),
                &mut encoder,
            )?;
            let compressed = encoder.finish()?;
            let decoded = Reader::decode_body(&mut decoder, 0, 2, &compressed, &mut out);
            if extra == 0 {
                let (_, data) = decoded?;
                assert_eq!(data.len(), LIMIT);
                assert!(data.iter().all(|&byte| byte == 42));
            } else {
                assert!(decoded.is_err());
            }
        }

        for method in [1, 2] {
            let bytes = vec![5; 3 * SECTOR];
            let mut record = encode_as(&bytes, method)?;
            assert!(record.len() - 5 <= 512);
            // Damage the GZIP CRC or ZLIB Adler-32. Both checks run after
            // the output exceeds the initial short-stream window.
            let checksum = record.len() - if method == 1 { 8 } else { 4 };
            record[checksum] ^= 1;
            assert!(Reader::decode_body(&mut decoder, 1, method, &record[5..], &mut out).is_err());
            record[checksum] ^= 1;
            let (_, data) = Reader::decode_body(&mut decoder, 2, method, &record[5..], &mut out)?;
            assert_eq!(data, bytes);
            let small = encode_as(b"next", method)?;
            let (_, data) = Reader::decode_body(&mut decoder, 3, method, &small[5..], &mut out)?;
            assert_eq!(data, b"next");
        }
        Ok(())
    }

    #[test]
    fn secondary_reader_sizes_its_buffer_for_selected_terrain_runs() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let pos = Region(0, 0);
        let mut writer = Writer::create(&tmp.path().join(pos.name()))?;
        for i in (0..128).rev() {
            writer.push(i, 7, &encode(&[i as u8])?)?;
        }
        writer.finish()?;
        let open = || ScanFile::open(tmp.path(), pos, false);
        let mut reader = open()?.reader_in_order(&[0, 10, 30, 50]);
        assert_eq!(reader.file.capacity(), SECTOR);
        let mut raw = Vec::new();
        let mut nbt = Vec::new();
        for i in [0, 10, 30, 50] {
            reader.decode(i, &mut raw, &mut nbt)?;
            assert_eq!(nbt, [i as u8]);
            assert!(reader.file.buffer().is_empty());
        }
        // Missing sidecar records don't break a contiguous run. Skipping
        // a physically present record does.
        let reader = open()?.reader_in_order(&[100, 150, 99, 98, 96]);
        assert_eq!(reader.file.capacity(), 3 * SECTOR);
        assert_eq!(reader.slots[100].read_ahead, 3);
        let order = reader.selected_slots(Mask::FULL);
        let reader = open()?.reader_in_order(&order);
        assert_eq!(reader.file.capacity(), usize::from(WINDOW_SECTORS) * SECTOR);
        Ok(())
    }

    #[test]
    fn shared_order_only_prefetches_contiguous_records_in_this_layer() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut writer = Writer::create(&temp.path().join("r.0.0.mca"))?;
        for (i, sectors) in [(4, 1), (1, 2), (2, 1), (6, 1), (0, 65)] {
            let raw = encode_as(&vec![i as u8; sectors * SECTOR - 5], 3)?;
            writer.push(i, 7, &raw)?;
        }
        writer.finish()?;
        let mut reader = Reader::open(temp.path(), Region(0, 0))?;
        // Slot nine is present only in the terrain layer. Records one
        // and two are still a contiguous run in this file.
        let order = [1, 9, 2, 4, 0, 6];
        reader.plan_layer_reads(&order);
        assert_eq!(
            [1, 2, 4, 0, 6].map(|i| reader.slots[i].read_ahead),
            [3, 1, 1, 64, 1]
        );
        let mut raw = Vec::new();
        for (i, left) in [(1, SECTOR), (2, 0), (4, 0), (0, 0), (6, 0)] {
            assert_eq!(reader.raw(i, &mut raw)?, 3);
            assert!(raw[5..].iter().all(|b| *b == i as u8));
            assert_eq!(reader.file.buffer().len(), left);
        }
        Ok(())
    }

    #[test]
    fn scans_borrow_without_changing_original_record_edits() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut writer = Writer::create(&temp.path().join("r.0.0.mca"))?;
        // The second record crosses the 64-sector window, and the third
        // exceeds the buffer entirely. The last one is compressed.
        let mut originals = Vec::new();
        for (i, sectors) in [63, 3, 65, 1].into_iter().enumerate() {
            let data = vec![i as u8 + 1; sectors * SECTOR - 5];
            let raw = encode_as(&data, if i == 3 { 2 } else { 3 })?;
            writer.push(i, 10, &raw)?;
            originals.push((raw, data));
        }
        writer.finish()?;
        let mut reader = Reader::open(temp.path(), Region(0, 0))?;
        let (mut buf, mut out) = (Vec::new(), Vec::new());
        for (step, i) in [0, 1, 2, 3, 0, 3, 2, 1].into_iter().enumerate() {
            let (method, bytes) = reader.decode_view(i, &mut buf, &mut out)?;
            assert_eq!(method, originals[i].0[4]);
            assert_eq!(bytes, originals[i].1);
            if step == 0 {
                assert_eq!(buf.capacity(), 0);
            }
            // Both the borrowed window and the split/large-record scratch
            // survive inspection without allocating a second payload.
            if step < 3 {
                assert_eq!(out.capacity(), 0);
            }
        }
        for (i, (raw, data)) in originals.iter().enumerate() {
            let (method, owned) = reader.decode_into(i, &mut buf, &mut out)?;
            assert_eq!(method, raw[4]);
            assert_eq!(owned, *data);
            assert_eq!(&out[..data.len()], data);
            assert_eq!(reader.compression(i)?, method);
            reader.decode(i, &mut buf, &mut out)?;
            assert_eq!(out, *data);
            assert_eq!(buf[..raw.len()], *raw);
            assert_eq!(buf.len(), raw.len().next_multiple_of(SECTOR));
        }
        Ok(())
    }

    #[test]
    fn repeated_external_scans_keep_stubs_for_edits_and_enforce_the_size_limit() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut writer = Writer::create(&temp.path().join("r.0.0.mca"))?;
        let mut cases = Vec::new();
        for (i, codec) in [3, 2, 1, 4].into_iter().enumerate() {
            let data = vec![i as u8 + 1; 2 * SECTOR + i];
            let external = temp.path().join(format!("c.{i}.0.mcc"));
            let record = encode_as(&data, codec)?;
            std::fs::write(&external, &record[5..])?;
            let stub = [0, 0, 0, 1, codec | 128];
            writer.push(i, 42, &stub)?;
            cases.push((stub, data));
        }
        writer.finish()?;
        let mut reader = Reader::open(temp.path(), Region(0, 0))?;
        let (mut buf, mut out) = (Vec::new(), Vec::new());
        for i in [0, 1, 3, 2, 0] {
            let (stub, data) = &cases[i];
            let (method, bytes) = reader.decode_view(i, &mut buf, &mut out)?;
            assert_eq!(method, stub[4]);
            assert_eq!(bytes, data);
            assert_eq!(buf.capacity(), 0);
        }
        for (i, (stub, data)) in cases.iter().enumerate() {
            assert_eq!(reader.decode(i, &mut buf, &mut out)?, stub[4]);
            assert_eq!(&out, data);
            assert_eq!(&buf[..5], stub);
            assert_eq!(buf.len(), SECTOR);
        }
        let mcc = reader.external(0);
        File::create(&mcc)?.set_len(LIMIT as u64 + 1)?;
        let capacity = out.capacity();
        let error = reader.decode_view(0, &mut buf, &mut out).unwrap_err();
        assert!(error.to_string().contains("oversized external record"));
        assert_eq!(out.capacity(), capacity);
        File::create(mcc)?.set_len(LIMIT as u64)?;
        let (method, bytes) = reader.decode_view(0, &mut buf, &mut out)?;
        assert_eq!(method, 0x83);
        assert_eq!(bytes.len(), LIMIT);
        assert_eq!(bytes[LIMIT - 1], 0);
        let (_, bytes) = reader.decode_view(1, &mut buf, &mut out)?;
        assert_eq!(bytes, cases[1].1);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn positioned_reads_track_short_fills_rewinds_and_failed_seeks() -> Result<()> {
        use std::io::{BufReader, ErrorKind, SeekFrom};

        let data: Vec<u8> = (0..97).collect();
        let mut file = tempfile::tempfile()?;
        file.write_all(&data)?;
        // Deliberately leave the underlying handle at EOF.
        let mut source = WindowedFile {
            file,
            limit: 7,
            offset: 0,
            seek_pending: true,
        };
        let mut buf = [0; 17];
        assert_eq!(source.read(&mut [])?, 0);
        assert!(source.seek_pending);
        assert_eq!(source.read(&mut buf)?, 7);
        assert_eq!(buf[..7], data[..7]);
        assert!(!source.seek_pending);
        assert_eq!(source.read(&mut buf)?, 7);
        assert_eq!(buf[..7], data[7..14]);
        assert_eq!(source.seek(SeekFrom::Current(-11))?, 3);
        for invalid in [SeekFrom::Current(-4), SeekFrom::Start(u64::MAX)] {
            assert_eq!(
                source.seek(invalid).unwrap_err().kind(),
                ErrorKind::InvalidInput
            );
            assert_eq!(source.stream_position()?, 3);
        }
        assert_eq!(source.seek(SeekFrom::End(-3))?, 94);
        assert_eq!(source.read(&mut buf)?, 3);
        assert_eq!(buf[..3], data[94..]);
        assert_eq!(source.read(&mut buf)?, 0);

        let mut reader = BufReader::with_capacity(13, source);
        reader.rewind()?;
        reader.read_exact(&mut buf[..2])?;
        assert_eq!(reader.fill_buf()?, &data[2..7]);
        for pos in [4, 53, 6, 80, 0] {
            let delta = pos as i64 - reader.stream_position()? as i64;
            reader.seek_relative(delta)?;
            reader.read_exact(&mut buf)?;
            assert_eq!(buf, data[pos..pos + buf.len()]);
            assert_eq!(reader.stream_position()?, (pos + buf.len()) as u64);
        }
        Ok(())
    }

    #[test]
    fn header_order_checks_every_sector_even_outside_the_selection() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let pos = Region(2, -7);
        let path = dir.path().join(pos.name());
        let mut data = vec![0u8; 16 * SECTOR];
        // Variable lengths, empty slots, gaps and exactly adjacent records.
        for (ranges, expected) in [
            ([(2, 3), (6, 3), (9, 5), (14, 2)], [0, 9, 65, 1023]),
            ([(9, 5), (5, 1), (14, 2), (2, 3)], [1023, 9, 0, 65]),
        ] {
            for (slot, (start, count)) in [0, 9, 65, 1023].into_iter().zip(ranges) {
                let loc: u32 = start << 8 | count;
                data[4 * slot..4 * slot + 4].copy_from_slice(&loc.to_be_bytes());
            }
            std::fs::write(&path, &data)?;
            let reader = Reader::open_slot(dir.path(), pos, 1023)?;
            assert_eq!(reader.order, expected);
            drop(reader);
            // Moving slot 65 back one sector introduces an overlap.
            let loc: u32 = (ranges[2].0 - 1) << 8 | ranges[2].1;
            data[65 * 4..66 * 4].copy_from_slice(&loc.to_be_bytes());
            std::fs::write(&path, &data)?;
            assert!(Reader::open_slot(dir.path(), pos, 1023).is_err());
        }
        Ok(())
    }

    #[test]
    fn sparse_read_ahead_follows_physical_runs_without_limiting_access() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pos = Region(2, -1);
        let mut writer = Writer::create(&temp.path().join(pos.name()))?;
        for (slot, sectors) in [(511, 2), (2, 1), (43, 66), (1023, 1)] {
            let body = vec![slot as u8; sectors * SECTOR - 5];
            writer.push(slot, 123, &encode_as(&body, 3)?)?;
        }
        writer.finish()?;
        let open = |slot| Reader::open_slot(temp.path(), pos, slot);
        assert_eq!(open(2)?.file.capacity(), SECTOR);
        assert_eq!(open(511)?.file.capacity(), 2 * SECTOR);
        assert_eq!(open(43)?.file.capacity(), 64 * SECTOR);
        assert!(!open(0)?.mask.contains(0));
        assert!(open(1024).is_err());
        assert_eq!(Reader::open(temp.path(), pos)?.file.capacity(), 64 * SECTOR);

        let mut wanted = Mask::default();
        for slot in [2, 511, 710, 1023] {
            wanted.set(slot, true);
        }
        let mut reader = Reader::open_for_scan(temp.path(), pos, &wanted, false)?;
        assert_eq!(reader.file.capacity(), 3 * SECTOR);
        let (mut buf, mut out) = (Vec::new(), Vec::new());
        // Read both adjacent records, then cross the buffer in both directions.
        for (i, size) in [(511, 2), (2, 1), (1023, 1), (43, 66), (2, 1)] {
            assert_eq!(reader.compression(i)?, 3);
            let (_, data) = reader.decode_view(i, &mut buf, &mut out)?;
            assert_eq!(data.len(), size * SECTOR - 5);
            assert!(data.iter().all(|b| *b == i as u8));
        }
        Ok(())
    }

    #[test]
    fn packed_reads_account_for_unused_trailing_sectors() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pos = Region(2, 3);
        let path = temp.path().join(pos.name());
        let mut writer = Writer::create(&path)?;
        for i in (0..65).rev() {
            writer.push(i, 17, &encode_as(&[i as u8], 3)?)?;
        }
        writer.finish()?;
        // Reverse order with no holes can use the default window.
        let packed = Reader::open(temp.path(), pos)?;
        assert_eq!(packed.slots[0].read_ahead, WINDOW_SECTORS);
        drop(packed);

        let file = File::options().write(true).open(&path)?;
        file.set_len(file.metadata()?.len() + (63 * SECTOR) as u64)?;
        drop(file);
        let mut reader = Reader::open(temp.path(), pos)?;
        assert_eq!(reader.compression(0)?, 3);
        assert_eq!(reader.file.buffer().len(), SECTOR);
        Ok(())
    }

    #[test]
    fn full_scans_stop_at_free_sectors_even_if_every_slot_is_occupied() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pos = Region(-1, 2);
        // Reverse the physical order and leave 56 free sectors after the
        // first eight records. The next run can still fill the entire buffer.
        let mut data = vec![0; (2 + 1024 + 56) * SECTOR];
        for i in 0..1024 {
            let physical = 1023 - i;
            let sector = 2 + physical + if physical < 8 { 0 } else { 56 };
            let loc = ((sector as u32) << 8) | 1;
            data[i * 4..][..4].copy_from_slice(&loc.to_be_bytes());
            let raw = encode_as(&(i as u32).to_be_bytes(), 3)?;
            data[sector * SECTOR..][..raw.len()].copy_from_slice(&raw);
        }
        std::fs::write(temp.path().join(pos.name()), data)?;
        let mut reader = Reader::open_for_scan(temp.path(), pos, &Mask::FULL, true)?;
        assert_eq!(reader.mask, Mask::FULL);
        assert_eq!(reader.file.capacity(), 64 * SECTOR);
        let (mut buf, mut out) = (Vec::new(), Vec::new());
        for i in reader.scan_order(Mask::FULL) {
            let (_, bytes) = reader.decode_view(i, &mut buf, &mut out)?;
            assert_eq!(bytes, (i as u32).to_be_bytes());
            // A borrowed record stays at the front of the buffer. Check the
            // physical read boundary independently of when it is consumed.
            let end = match i {
                1016..=1023 => 2 + 8,
                1015 => 2 + 8 + 56 + 64,
                _ => continue,
            };
            let position = reader.file.get_mut().file.stream_position()?;
            assert_eq!(position, (end * SECTOR) as u64);
        }
        Ok(())
    }

    #[test]
    fn scattered_scans_limit_each_fill_even_past_one_eighth_of_a_region() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pos = Region(-3, 7);
        let mut writer = Writer::create(&temp.path().join(pos.name()))?;
        let mut wanted = Mask::default();
        // Reverse physical order. The first two selected chunks are near
        // each other. The others are isolated, including the final record.
        for page in 0..1024 {
            let i = 1023 - page;
            writer.push(i, 17, &encode_as(&(i as u32).to_be_bytes(), 3)?)?;
            wanted.set(i, page == 0 || page == 4 || (page >= 15 && page % 8 == 7));
        }
        writer.finish()?;
        assert_eq!(wanted.len(), 129);
        let mut reader = Reader::open_for_scan(temp.path(), pos, &wanted, false)?;
        let (mut buf, mut out) = (Vec::new(), Vec::new());
        for i in reader.scan_order(wanted) {
            assert_eq!(reader.compression(i)?, 3);
            // A five-sector read covers the leading pair. No other
            // selected slot should fetch an unrelated tail.
            let pages = if i == 1023 { 5 } else { 1 };
            assert_eq!(reader.file.buffer().len(), pages * SECTOR);
            let (_, data) = reader.decode_view(i, &mut buf, &mut out)?;
            assert_eq!(data, (i as u32).to_be_bytes());
        }
        // A hint must not restrict subsequent reads outside the selection.
        for i in [811, 3, 1019, 1023] {
            reader.decode(i, &mut buf, &mut out)?;
            assert_eq!(out, (i as u32).to_be_bytes());
        }
        Ok(())
    }

    #[test]
    fn planned_reads_handle_split_records_and_unpadded_final_sectors() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pos = Region(1, -1);
        let path = temp.path().join(pos.name());
        let mut writer = Writer::create(&path)?;
        // Slot 7 straddles the first 64-sector fill. Slot 9 is larger
        // than the buffer. Slot 1 separates the final record by four sectors.
        let mut wanted = Mask::default();
        let mut originals = Vec::new();
        for (i, sectors) in [(8, 63), (7, 3), (9, 255), (1, 4), (2, 1)] {
            let size = if i == 2 { 37 } else { sectors * SECTOR - 5 };
            let raw = encode_as(&vec![i as u8; size], 3)?;
            writer.push(i, 5, &raw)?;
            wanted.set(i, i != 1);
            originals.push((i, raw));
        }
        writer.finish()?;
        let padding = SECTOR - originals.last().unwrap().1.len();
        let len = path.metadata()?.len();
        File::options()
            .write(true)
            .open(&path)?
            .set_len(len - padding as u64)?;
        let mut reader = Reader::open_for_scan(temp.path(), pos, &wanted, false)?;
        assert_eq!(reader.file.capacity(), 64 * SECTOR);
        assert_eq!(reader.slots[9].read_ahead, 64);
        assert_eq!(reader.slots[2].read_ahead, 1);
        let (mut buf, mut out) = (Vec::new(), Vec::new());
        for (i, raw) in originals.iter().filter(|(i, _)| wanted.contains(*i)) {
            let (_, bytes) = reader.decode_view(*i, &mut buf, &mut out)?;
            assert_eq!(bytes, &raw[5..]);
        }
        for (i, raw) in originals.iter().rev() {
            reader.decode(*i, &mut buf, &mut out)?;
            assert_eq!(&buf, raw);
            assert_eq!(out, raw[5..]);
        }
        Ok(())
    }

    #[test]
    fn reads_span_selected_groups_in_physical_order() {
        let mut header = Header {
            mask: Mask::FULL,
            slots: Box::new([Entry::default(); 1024]),
            order: (0..1024).collect(),
            packed: true,
        };
        let mut scattered = Mask::default();
        let mut adjacent = Mask::default();
        for (i, entry) in header.slots.iter_mut().enumerate() {
            entry.sector = i as u32 + 2;
            entry.sectors = 1;
            scattered.set(i, i % 8 == 0);
            adjacent.set(i, i < 128);
        }
        assert_eq!(header.plan_reads(&scattered), SECTOR);
        assert_eq!(header.plan_reads(&adjacent), 64 * SECTOR);
        // Double the selection without making the distant pairs share a read.
        for i in (1..1024).step_by(8) {
            scattered.set(i, true);
        }
        assert_eq!(header.plan_reads(&scattered), 2 * SECTOR);
    }

    #[test]
    fn a_physical_scan_keeps_slot_ids_timestamps_and_sparse_limits() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let pos = Region(-1, 7);
        let mut writer = Writer::create(&temp.path().join(pos.name()))?;
        let physical = [1023, 0, 65, 500, 4];
        for &slot in &physical {
            let data = vec![slot as u8; 4096 + slot];
            writer.push(slot, slot as u32 + 13, &encode_as(&data, 3)?)?;
        }
        writer.finish()?;
        let mut reader = Reader::open(temp.path(), pos)?;
        assert_eq!(reader.scan_order(Mask::FULL).collect::<Vec<_>>(), physical);
        let mut within = Mask::FULL;
        within.set(0, false);
        within.set(500, false);
        let (mut buf, mut data) = (vec![], vec![]);
        let mut visited = Vec::new();
        for i in reader.scan_order(within) {
            assert_eq!(reader.slots[i].timestamp, i as u32 + 13);
            let (codec, bytes) = reader.decode_view(i, &mut buf, &mut data)?;
            assert_eq!(codec, 3);
            assert_eq!(bytes, vec![i as u8; 4096 + i]);
            visited.push(i);
        }
        assert_eq!(visited, [1023, 65, 4]);
        Ok(())
    }

    #[test]
    fn reuse_deflate_across_formats_and_independently_decode_each_record() -> Result<()> {
        let mut encoder = None;
        let mut raw = Vec::new();
        encode_into(&mut encoder, &mut raw, &[1; 77], 3)?;
        assert!(encoder.is_none());
        for (method, len) in [
            (2, 1),
            (129, 262144),
            (130, 0),
            (1, 333),
            (2, 65538),
            (129, 5),
        ] {
            let mut state = 1234_u32;
            let source: Vec<u8> = (0..len)
                .map(|_| {
                    state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                    (state >> 24) as u8
                })
                .collect();
            encode_into(&mut encoder, &mut raw, &source, method)?;
            assert_eq!(be(&raw) as usize + 4, raw.len());
            assert_eq!(raw[4], method);
            let mut decoded = Vec::new();
            let body = &raw[5..];
            if method & 127 == 1 {
                let mut stream = flate2::bufread::GzDecoder::new(body);
                stream.read_to_end(&mut decoded)?;
                assert!(stream.into_inner().is_empty());
            } else {
                let mut stream = flate2::bufread::ZlibDecoder::new(body);
                stream.read_to_end(&mut decoded)?;
                assert!(stream.into_inner().is_empty());
            }
            assert!(decoded == source);
        }
        Ok(())
    }

    #[test]
    fn borrowed_chunks_hide_stale_tail_across_codecs_and_sizes() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut writer = Writer::create(&temp.path().join("r.0.0.mca"))?;
        let records = [(1, 62000), (2, 300), (1, 2001), (3, 5), (4, 4200), (2, 195)];
        for (slot, (codec, n)) in records.into_iter().enumerate() {
            writer.push(slot, 0, &encode_as(&vec![slot as u8; n], codec)?)?;
        }
        writer.finish()?;
        let mut reader = Reader::open(temp.path(), Region(0, 0))?;
        let (mut buf, mut data) = (vec![], vec![]);
        for (slot, (codec, n)) in records.into_iter().enumerate() {
            let (actual, bytes) = reader.decode_view(slot, &mut buf, &mut data)?;
            assert_eq!(actual, codec);
            assert_eq!(bytes.len(), n);
            assert!(bytes.iter().all(|&b| b == slot as u8));
            if slot == 1 {
                assert!(data.len() >= 62000)
            }
        }
        assert_eq!(reader.decode(3, &mut buf, &mut data)?, 3);
        assert_eq!(data, &[3; 5]);
        Ok(())
    }
}
