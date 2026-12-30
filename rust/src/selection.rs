#[path = "selection_expand.rs"]
mod expand;
#[path = "selection_mask.rs"]
mod stored;
pub use stored::StoredMask;

use crate::write_progress::WriteProgress;
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    io::{BufRead, Read, Write},
    path::Path,
};

/// Both coordinates are in regions. Slots use Minecraft's z * 32 + x order.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct Region(pub i32, pub i32);

impl Region {
    pub fn new(x: i32, z: i32) -> Result<Self> {
        ensure!(
            x.unsigned_abs() <= 4_000_000 && z.unsigned_abs() <= 4_000_000,
            "region outside supported block coordinates"
        );
        Ok(Self(x, z))
    }
    pub fn at(x: i32, z: i32) -> (Self, usize) {
        (Self(x >> 5, z >> 5), ((z & 31) * 32 + (x & 31)) as usize)
    }
    pub fn chunk(self, i: usize) -> (i32, i32) {
        (self.0 * 32 + (i % 32) as i32, self.1 * 32 + (i / 32) as i32)
    }
    pub fn name(self) -> String {
        format!("r.{}.{}.mca", self.0, self.1)
    }
    pub fn parse(name: &str) -> Option<Self> {
        let (x, z) = name
            .strip_prefix("r.")?
            .strip_suffix(".mca")?
            .split_once('.')?;
        let r = Self::new(x.parse().ok()?, z.parse().ok()?).ok()?;
        (r.name() == name).then_some(r)
    }
}

/// Inclusive chunk coordinates shared by map drags and position filters.
/// Keep the corners ordered so reversed drags and negative coordinates work
/// the same way as a query typed from either corner.
#[derive(Clone, Copy, Debug)]
pub struct ChunkRect {
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
}

impl ChunkRect {
    pub fn new(x0: i32, z0: i32, x1: i32, z1: i32) -> Self {
        Self {
            min_x: x0.min(x1),
            min_z: z0.min(z1),
            max_x: x0.max(x1),
            max_z: z0.max(z1),
        }
    }

    pub fn contains(self, x: i32, z: i32) -> bool {
        (self.min_x..=self.max_x).contains(&x) && (self.min_z..=self.max_z).contains(&z)
    }

    /// Includes empty slots. Intersect with terrain occupancy when painting chunks.
    pub fn mask(self, region: Region) -> Mask {
        let (x, z) = region.chunk(0);
        let (end_x, end_z) = region.chunk(1023);
        if self.max_x < x || self.min_x > end_x || self.max_z < z || self.min_z > end_z {
            return Mask::default();
        }
        if self.contains(x, z) && self.contains(end_x, end_z) {
            return Mask::FULL;
        }
        // Clip before subtracting. Either corner can be at an i32 limit.
        let left = self.min_x.max(x) - x;
        let right = end_x - self.max_x.min(end_x);
        let top = (self.min_z.max(z) - z) as usize;
        let bottom = (self.max_z.min(end_z) - z) as usize;
        let mut rows = [0u32; 32];
        rows[top..=bottom].fill((u32::MAX << left) & (u32::MAX >> right));
        Mask(std::array::from_fn(|i| {
            u64::from(rows[2 * i]) | (u64::from(rows[2 * i + 1]) << 32)
        }))
    }
}

#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Hash)]
pub struct Mask(pub [u64; 16]);

impl Mask {
    pub const FULL: Self = Self([u64::MAX; 16]);
    pub fn contains(&self, i: usize) -> bool {
        self.0[i / 64] & (1 << (i % 64)) != 0
    }
    pub fn set(&mut self, i: usize, on: bool) {
        let bit = 1 << (i % 64);
        if on {
            self.0[i / 64] |= bit
        } else {
            self.0[i / 64] &= !bit
        }
    }
    pub fn len(&self) -> u32 {
        self.0.iter().map(|n| n.count_ones()).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.0 == [0; 16]
    }
    pub fn inverted(self) -> Self {
        Self(self.0.map(|n| !n))
    }
    pub fn intersect(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] & other.0[i]))
    }
    pub fn union(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] | other.0[i]))
    }
    /// The two bounding slots may themselves be empty. Each word covers two
    /// adjacent rows, so folding the halves gives the occupied X coordinates.
    pub fn bounds(&self) -> Option<(usize, usize)> {
        let first = self.0.iter().position(|&w| w != 0)?;
        let last = self.0.iter().rposition(|&w| w != 0)?;
        let rows = self.0.iter().fold(0u64, |a, w| a | w);
        let columns = (rows | (rows >> 32)) as u32;
        let top = first * 2 + usize::from(self.0[first] as u32 == 0);
        let bottom = last * 2 + usize::from(self.0[last] >> 32 != 0);
        Some((
            top * 32 + columns.trailing_zeros() as usize,
            bottom * 32 + 31 - columns.leading_zeros() as usize,
        ))
    }
    /// Visit up to four destination regions for a chunk offset. Split the
    /// horizontal shift at each 32-bit row so bits never bleed into the next Z.
    pub fn translated(
        self,
        region: Region,
        (dx, dz): (i32, i32),
        mut visit: impl FnMut(Region, Self),
    ) {
        let base = Region(region.0 + (dx >> 5), region.1 + (dz >> 5));
        let (sx, sz) = ((dx & 31) as usize, (dz & 31) as usize);
        if sx == 0 && sz == 0 {
            if !self.is_empty() {
                visit(base, self);
            }
            return;
        }

        // Place all 32 rows at their destination Z first. Splitting at row 32
        // handles the region boundary, including an odd shift between words.
        let mut rows = [0u32; 64];
        let (pairs, _) = rows[sz..sz + 32].as_chunks_mut::<2>();
        for (pair, word) in pairs.iter_mut().zip(self.0) {
            *pair = [word as u32, (word >> 32) as u32];
        }

        // The low sx bits in each destination row come from its western
        // neighbor. Mask both halves of a word to shift two rows at a time.
        let low = (1u64 << sx) - 1;
        let carry = low | (low << 32);
        let height = if sz == 0 { 32 } else { 64 };
        let (bands, _) = rows[..height].as_chunks::<32>();
        for (dz, band) in bands.iter().enumerate() {
            let words: [u64; 16] = std::array::from_fn(|i| {
                u64::from(band[i * 2]) | (u64::from(band[i * 2 + 1]) << 32)
            });
            let z = base.1 + dz as i32;
            let west = Self(words.map(|w| (w << sx) & !carry));
            if !west.is_empty() {
                visit(Region(base.0, z), west);
            }
            if sx != 0 {
                let east = Self(words.map(|w| (w >> (32 - sx)) & carry));
                if !east.is_empty() {
                    visit(Region(base.0 + 1, z), east);
                }
            }
        }
    }
    pub fn indices(self) -> impl Iterator<Item = usize> {
        self.0.into_iter().enumerate().flat_map(|(word, mut n)| {
            std::iter::from_fn(move || {
                if n == 0 {
                    return None;
                }
                let bit = n.trailing_zeros() as usize;
                n &= n - 1;
                Some(word * 64 + bit)
            })
        })
    }
}

/// How an incoming CSV or completed filter affects the current mask.
#[derive(Debug, Copy, Clone, Default, Eq, PartialEq)]
pub enum Combine {
    #[default]
    Replace,
    Add,
    Subtract,
    Intersect,
}

/// Only deviations from the global selection are stored, even for inverted CSVs.
#[derive(Default, Debug, Clone, Eq, PartialEq)]
pub struct Selection {
    pub inverted: bool,
    pub regions: BTreeMap<Region, StoredMask>,
}

impl Selection {
    /// Test the coordinate selection itself, independent of generated terrain.
    pub fn is_empty(&self) -> bool {
        !self.inverted && self.regions.is_empty()
    }

    pub fn combine(&self, mut incoming: Self, mode: Combine) -> Self {
        match mode {
            Combine::Replace => incoming,
            Combine::Subtract | Combine::Intersect => {
                if mode == Combine::Subtract {
                    incoming.inverted = !incoming.inverted;
                }
                incoming.clip(self);
                incoming
            }
            // Only exclusions that were absent from both masks survive.
            Combine::Add if self.inverted => {
                let mut result = self.clone();
                result.regions.retain(|&r, excluded| {
                    excluded.replace(excluded.intersect(incoming.mask(r).inverted()));
                    !excluded.is_empty()
                });
                result
            }
            Combine::Add => {
                for (&r, selected) in &self.regions {
                    incoming.set_mask(r, incoming.mask(r).union(**selected));
                }
                incoming
            }
        }
    }
    pub fn mask(&self, r: Region) -> Mask {
        let mask = self.regions.get(&r).map(|m| **m).unwrap_or_default();
        if self.inverted { mask.inverted() } else { mask }
    }
    pub fn set_mask(&mut self, r: Region, mask: Mask) {
        let value = if self.inverted { mask.inverted() } else { mask };
        if value.is_empty() {
            self.regions.remove(&r);
        } else {
            self.regions.insert(r, value.into());
        }
    }
    /// Add raw CSV bits, which are exclusions when inverted. Avoid allocating
    /// a temporary empty mask when a whole region enters the selection.
    pub fn union_raw(&mut self, r: Region, bits: Mask) {
        if !bits.is_empty() {
            self.regions
                .entry(r)
                .and_modify(|m| m.replace(m.union(bits)))
                .or_insert_with(|| bits.into());
        }
    }
    pub fn set(&mut self, x: i32, z: i32, on: bool) {
        let (r, i) = Region::at(x, z);
        let mask = self.regions.entry(r).or_default();
        mask.set(i, on != self.inverted);
        if mask.is_empty() {
            self.regions.remove(&r);
        }
    }
    pub fn contains(&self, x: i32, z: i32) -> bool {
        let (r, i) = Region::at(x, z);
        self.inverted ^ self.regions.get(&r).is_some_and(|m| m.contains(i))
    }
    /// Grow a query result, retaining the original search scope at its edges.
    pub fn expand_within(mut self, radius: i32, limit: Option<&Selection>) -> Result<Self> {
        if radius != 0 {
            let allowed = limit.filter(|s| !s.inverted).map(|s| &s.regions);
            self = self.expand_into_while(radius, allowed, || true)?;
            if let Some(scope) = limit.filter(|s| s.inverted) {
                self.clip(scope);
            }
        }
        Ok(self)
    }

    pub fn expand(&self, radius: i32) -> Result<Self> {
        self.expand_while(radius, || true)
    }
    pub fn expand_while(&self, radius: i32, active: impl Fn() -> bool) -> Result<Self> {
        self.expand_into_while(radius, None::<&BTreeMap<Region, Mask>>, active)
    }

    /// Compute the same disc as expand_while, intersecting each outgoing
    /// region with the finite destination before inserting it in the result.
    /// Missing destination regions are empty. Seeds may lie outside it.
    pub fn expand_into_while(
        &self,
        radius: i32,
        available: Option<&BTreeMap<Region, impl std::borrow::Borrow<Mask>>>,
        active: impl Fn() -> bool,
    ) -> Result<Self> {
        ensure!(active(), "Expansion cancelled");
        if radius == 0 {
            let Some(available) = available else {
                return Ok(self.clone());
            };
            let mut out = Self::default();
            for (&r, mask) in available {
                ensure!(active(), "Expansion cancelled");
                out.set_mask(r, mask.borrow().intersect(self.mask(r)));
            }
            return Ok(out);
        }
        ensure!(
            !self.inverted && (1..=128).contains(&radius),
            "expected a non-inverted selection and radius 1..128"
        );
        expand::grow(self, radius, available, active)
    }
    pub fn clip(&mut self, limit: &Selection) {
        if self.inverted && limit.inverted {
            // Keep the existing map and extend its exclusions in place.
            for (&r, m) in &limit.regions {
                self.union_raw(r, **m);
            }
        } else if self.inverted {
            let mut common = limit.clone();
            common.clip(self);
            *self = common;
        } else {
            self.regions.retain(|&r, m| {
                m.replace(m.intersect(limit.mask(r)));
                !m.is_empty()
            });
        }
    }
    pub fn load(path: &Path) -> Result<Self> {
        Self::read(std::io::BufReader::new(std::fs::File::open(path)?))
    }
    /// Load a desktop selection, reporting the percentage read instead of a region count.
    pub fn load_tracked(path: &Path, progress: &crate::query::Progress) -> Result<Self> {
        let file = std::fs::File::open(path)?;
        let input = CsvInput {
            total: file.metadata()?.len(),
            reader: file,
            progress,
            read: 0,
        };
        let selection = Self::read(std::io::BufReader::new(input))?;
        ensure!(!progress.cancelled(), "CSV load cancelled");
        Ok(selection)
    }
    pub fn read(reader: impl BufRead) -> Result<Self> {
        let mut rows = CsvRows::new(reader);
        let mut regions = CsvRegions::Ordered(Vec::new());
        let mut previous = None;
        let mut first = StoredMask::FULL;
        let mut mask = &mut first;
        while let Some((region, index)) = rows.next_row(None)? {
            if previous != Some(region) {
                mask = regions.start(region, index.is_some());
                previous = Some(region);
            }
            if let Some(i) = index {
                mask.include(i);
            } else {
                *mask = StoredMask::FULL;
            }
        }
        Ok(Self {
            inverted: rows.inverted,
            regions: regions.finish(),
        })
    }
    pub fn write(&self, out: impl Write) -> Result<()> {
        self.write_rows(out, None)
    }
    pub fn save_csv(&self, output: &Path, progress: &WriteProgress) -> Result<()> {
        progress.save_file(output, |file| {
            progress.layer("CSV", self.regions.len())?;
            self.write_rows(std::io::BufWriter::new(file), Some(progress))
        })
    }
    fn write_rows(&self, mut out: impl Write, progress: Option<&WriteProgress>) -> Result<()> {
        if self.inverted {
            writeln!(out, "inverted")?;
        }
        let mut row = Vec::with_capacity(48);
        for (&r, mask) in &self.regions {
            if let Some(p) = progress {
                p.check()?;
            }
            // A radius can cross the coordinate limit before a scope or
            // world clips it. Only publish selections we can read back.
            Region::new(r.0, r.1)
                .with_context(|| format!("cannot save CSV region {},{}", r.0, r.1))?;
            row.clear();
            append_pair(&mut row, r.0, r.1);
            if **mask == Mask::FULL {
                row.push(b'\n');
                out.write_all(&row)?;
            } else {
                row.push(b';');
                let prefix = row.len();
                for i in mask.indices() {
                    let (x, z) = r.chunk(i);
                    row.truncate(prefix);
                    append_pair(&mut row, x, z);
                    row.push(b'\n');
                    out.write_all(&row)?;
                }
            }
            if let Some(p) = progress {
                p.prepared();
            }
        }
        out.flush()?;
        Ok(())
    }
}

#[cfg(windows)]
#[path = "selection_save.rs"]
mod save;

// Includes the line ending. A regular four-coordinate row needs under 50 bytes.
const MAX_CSV_ROW_BYTES: usize = 64 * 1024;

struct CsvRows<R> {
    reader: R,
    line: String,
    line_no: usize,
    inverted: bool,
}

impl<R: BufRead> CsvRows<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            line: String::new(),
            line_no: 0,
            inverted: false,
        }
    }

    fn next_row(
        &mut self,
        validating: Option<&WriteProgress>,
    ) -> Result<Option<(Region, Option<usize>)>> {
        loop {
            let bytes = match self.reader.fill_buf() {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                other => other?,
            };
            if bytes.is_empty() {
                return Ok(None);
            }
            self.line_no += 1;
            let line_no = self.line_no;
            let (region, index) = if let Some((values, count, used)) = numeric_row(bytes) {
                self.reader.consume(used);
                csv_coordinates(values, count, line_no)?
            } else {
                self.line.clear();
                if let Some(progress) = validating {
                    progress.check()?;
                }
                // Read one extra byte to distinguish an exact fit from a truncated row.
                self.reader
                    .by_ref()
                    .take(MAX_CSV_ROW_BYTES as u64 + 1)
                    .read_line(&mut self.line)?;
                ensure!(
                    self.line.len() <= MAX_CSV_ROW_BYTES,
                    "CSV line {line_no} exceeds {MAX_CSV_ROW_BYTES} bytes"
                );
                let s = self.line.trim_start_matches('\u{feff}').trim();
                if s.is_empty() {
                    continue;
                }
                if line_no == 1 && s == "inverted" {
                    self.inverted = true;
                    continue;
                }
                csv_row(s, line_no)?
            };
            return Ok(Some((region, index)));
        }
    }
}

/// Native exports group rows by region in increasing key order. Load the
/// tree once at the end. On the first out-of-order key, switch permanently
/// to lookups so revisiting a region can never discard previously read bits.
enum CsvRegions {
    Ordered(Vec<(Region, StoredMask)>),
    Unordered(BTreeMap<Region, StoredMask>),
}

impl CsvRegions {
    fn start(&mut self, region: Region, partial: bool) -> &mut StoredMask {
        if let Self::Ordered(rows) = self
            && rows.last().is_some_and(|(last, _)| *last >= region)
        {
            *self = Self::Unordered(std::mem::take(rows).into_iter().collect());
        }
        let initial = || {
            if partial {
                StoredMask::default()
            } else {
                StoredMask::FULL
            }
        };
        match self {
            Self::Ordered(rows) => {
                rows.push((region, initial()));
                &mut rows.last_mut().unwrap().1
            }
            Self::Unordered(map) => map.entry(region).or_insert_with(initial),
        }
    }

    fn finish(self) -> BTreeMap<Region, StoredMask> {
        match self {
            Self::Ordered(rows) => rows.into_iter().collect(),
            Self::Unordered(map) => map,
        }
    }
}

/// Check between buffered reads, including inside an unusually long row.
/// Only complete CSVs are returned to the caller.
struct CsvInput<'a, R> {
    reader: R,
    progress: &'a crate::query::Progress,
    read: u64,
    total: u64,
}

impl<R: Read> Read for CsvInput<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.progress.cancelled() {
            return Err(std::io::Error::other("CSV load cancelled"));
        }
        let n = self.reader.read(buf)?;
        self.read += n as u64;
        self.progress.report_bytes(self.read, self.total);
        Ok(n)
    }
}

fn csv_row(line: &str, line_no: usize) -> Result<(Region, Option<usize>)> {
    let mut values = [0; 4];
    let mut count = 0;
    for field in line.split(';') {
        let value = field
            .trim()
            .parse::<i32>()
            .with_context(|| format!("invalid coordinate on CSV line {line_no}"))?;
        if let Some(slot) = values.get_mut(count) {
            *slot = value;
        }
        count += 1;
    }
    ensure!(
        matches!(count, 2 | 4),
        "expected two or four coordinates on CSV line {line_no}"
    );
    csv_coordinates(values, count, line_no)
}

// Ordinary exported rows can be parsed directly from the input buffer.
// Return the four slots, the number used and the byte count including EOL.
// Consume nothing on a partial row or an unfamiliar spelling. read_line
// handles those cases, including UTF-8 validation and detailed diagnostics.
fn numeric_row(bytes: &[u8]) -> Option<([i32; 4], usize, usize)> {
    let mut values = [0; 4];
    let mut cursor = 0;
    for (i, value) in values.iter_mut().enumerate() {
        let negative = *bytes.get(cursor)? == b'-';
        cursor += usize::from(negative);
        let first = cursor;
        let mut n = 0;
        // A supported chunk coordinate has at most nine significant digits.
        // Stop before a tenth to avoid overflow. The general parser still
        // accepts padded coordinates and checks the full i32 range.
        while cursor - first < 9 {
            let digit = bytes.get(cursor)?.wrapping_sub(b'0');
            if digit > 9 {
                break;
            }
            n = 10 * n + i32::from(digit);
            cursor += 1;
        }
        if cursor == first {
            return None;
        }
        *value = if negative { -n } else { n };
        match *bytes.get(cursor)? {
            b';' => cursor += 1,
            b'\n' if matches!(i, 1 | 3) => return Some((values, i + 1, cursor + 1)),
            b'\r' if matches!(i, 1 | 3) && bytes.get(cursor + 1) == Some(&b'\n') => {
                return Some((values, i + 1, cursor + 2));
            }
            _ => return None,
        }
    }
    None
}

fn csv_coordinates(
    values: [i32; 4],
    count: usize,
    line_no: usize,
) -> Result<(Region, Option<usize>)> {
    let [rx, rz, x, z] = values;
    let region = Region::new(rx, rz)?;
    if count == 2 {
        return Ok((region, None));
    }
    let (actual, index) = Region::at(x, z);
    ensure!(
        actual == region,
        "chunk outside its region on CSV line {line_no}"
    );
    Ok((region, Some(index)))
}

fn append_pair(row: &mut Vec<u8>, x: i32, z: i32) {
    let mut buf = itoa::Buffer::new();
    row.extend_from_slice(buf.format(x).as_bytes());
    row.push(b';');
    row.extend_from_slice(buf.format(z).as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Progress;
    use std::io::BufReader;

    #[test]
    fn whole_and_partial_rows_round_trip_across_mask_storage_changes() -> Result<()> {
        for prefix in ["", "inverted\n"] {
            for rows in ["-1;0\n0;0;1;0\n-1;0;-32;2\n", "-1;0;-32;2\n0;0;1;0\n-1;0\n"] {
                let raw = format!("{prefix}{rows}");
                let mut selection = Selection::read(raw.as_bytes())?;
                let snapshot = selection.clone();
                let mut canonical = Vec::new();
                selection.write(&mut canonical)?;
                assert_eq!(canonical, format!("{prefix}-1;0\n0;0;1;0\n").as_bytes());
                assert_eq!(Selection::read(&canonical[..])?, snapshot);
                let included = !selection.inverted;
                selection.set(-1, 31, !included);
                assert_ne!(selection, snapshot);
                assert_eq!(snapshot.contains(-1, 31), included);
                selection.set(-1, 31, included);
                assert_eq!(selection, snapshot);
            }
        }
        Ok(())
    }

    #[test]
    fn csv_buffer_boundaries_preserve_coordinates_and_diagnostics() {
        // At capacity 1 no complete row fits, so read_line always handles it.
        // Larger capacities exercise combinations of both readers.
        let prefix = "\u{feff}inverted\r\n-1;-1;-1;-32\n\n1;2\r\n";
        let read = |input: &[u8], capacity| {
            Selection::read(BufReader::with_capacity(capacity, input))
                .map_err(|error| format!("{error:#}"))
        };
        let padded = format!("0;0;{}1;0\n", "0".repeat(8192));
        for row in [
            "-4000000;4000000;-128000000;128000031\r\n",
            "0;0;-0;0\n0;0;0;31\n-1;-1\n0;0;3;4",
            " 0 ;\u{2009} 0 ; +12 ; 8 \r\n",
            padded.as_str(),
            "0;0;1;32\r\n",
            "0;0;0000000000000000000;-2147483648\n",
            "0;0;0;4294967296\n",
            "0;0;0;999999999\n",
            "0;0;0;-\n",
            "0;0;0;1;2\n",
            "0;0;0;\n",
            "0;0;0;0\r1;2\n",
        ] {
            let input = format!("{prefix}{row}");
            let expected = read(input.as_bytes(), 1);
            for capacity in (2..=64).chain([8192, input.len()]) {
                assert_eq!(
                    read(input.as_bytes(), capacity),
                    expected,
                    "capacity {capacity}"
                );
            }
        }
        let invalid = b"0;0;1;1\r\n0;0;2;2\xff\n";
        for capacity in 1..=invalid.len() {
            assert!(read(invalid, capacity).is_err());
        }
    }

    #[test]
    fn csv_limits_each_row_without_consuming_the_rest_of_the_file() -> Result<()> {
        let row = format!("0;0;{}1;0\n", "0".repeat(MAX_CSV_ROW_BYTES - 8));
        assert_eq!(row.len(), MAX_CSV_ROW_BYTES);
        assert!(Selection::read(row.repeat(2).as_bytes())?.contains(1, 0));

        let oversized = "0".repeat(4 * MAX_CSV_ROW_BYTES);
        let input = format!("0;0\n{oversized};0");
        let mut bytes = input.as_bytes();
        let error = Selection::read(&mut bytes).unwrap_err();
        assert_eq!(error.to_string(), "CSV line 2 exceeds 65536 bytes");
        assert_eq!(input.len() - bytes.len(), 4 + MAX_CSV_ROW_BYTES + 1);
        Ok(())
    }

    #[test]
    fn csv_retries_interrupted_reads_before_and_between_rows() -> Result<()> {
        struct Interrupted(&'static [u8], bool);
        impl Read for Interrupted {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                self.1 = !self.1;
                if self.1 {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                self.0.read(buf)
            }
        }
        let rows = b"0;0;1;1\n0;0;2;2\n-1;0;-1;0";
        let reader = BufReader::with_capacity(8, Interrupted(rows, false));
        assert_eq!(Selection::read(reader)?, Selection::read(rows.as_slice())?);
        Ok(())
    }

    #[test]
    fn csv_cancel_stops_before_reading_another_buffer() -> Result<()> {
        let progress = Progress::default();
        let rows = b"0;0;1;2\n0;0;3;4\n";
        let input = CsvInput {
            reader: rows.as_slice(),
            progress: &progress,
            read: 0,
            total: rows.len() as u64,
        };
        // Leave the first row in the buffer. Cancellation must prevent a
        // second read and discard even that valid first coordinate.
        let mut reader = BufReader::with_capacity(8, input);
        assert_eq!(reader.fill_buf()?, &rows[..8]);
        assert_eq!(progress.completed(), 50);
        progress.cancel();
        let err = Selection::read(&mut reader).unwrap_err();
        assert_eq!(err.to_string(), "CSV load cancelled");
        assert_eq!(reader.get_ref().reader, &rows[8..]);
        Ok(())
    }

    #[test]
    fn csv_load_reports_file_progress_and_matches_untracked_input() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("test.csv");
        for contents in [String::new(), "0;0;1;2\r\n-1;0\n".repeat(2048)] {
            std::fs::write(&path, contents)?;
            let progress = Progress::default();
            assert_eq!(
                Selection::load_tracked(&path, &progress)?,
                Selection::load(&path)?
            );
            assert_eq!(progress.completed(), 100);
            let stopped = Progress::default();
            stopped.cancel();
            assert!(Selection::load_tracked(&path, &stopped).is_err());
            assert_eq!(stopped.completed(), 0);
        }
        Ok(())
    }
}
