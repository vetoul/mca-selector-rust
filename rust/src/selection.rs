#[path = "selection_expand.rs"]
mod expand;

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
    pub regions: BTreeMap<Region, Mask>,
}

impl Selection {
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
                    *excluded = excluded.intersect(incoming.mask(r).inverted());
                    !excluded.is_empty()
                });
                result
            }
            Combine::Add => {
                for (&r, selected) in &self.regions {
                    incoming.set_mask(r, incoming.mask(r).union(*selected));
                }
                incoming
            }
        }
    }
    pub fn mask(&self, r: Region) -> Mask {
        let mask = self.regions.get(&r).copied().unwrap_or_default();
        if self.inverted { mask.inverted() } else { mask }
    }
    pub fn set_mask(&mut self, r: Region, mask: Mask) {
        let value = if self.inverted { mask.inverted() } else { mask };
        if value.is_empty() {
            self.regions.remove(&r);
        } else {
            self.regions.insert(r, value);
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
        self.expand_into_while(radius, None, active)
    }

    /// Compute the same disc as expand_while, intersecting each outgoing
    /// region with the finite destination before inserting it in the result.
    /// Missing destination regions are empty. Seeds may lie outside it.
    pub fn expand_into_while(
        &self,
        radius: i32,
        available: Option<&BTreeMap<Region, Mask>>,
        active: impl Fn() -> bool,
    ) -> Result<Self> {
        ensure!(active(), "Expansion cancelled");
        if radius == 0 {
            let Some(available) = available else {
                return Ok(self.clone());
            };
            let mut out = Self::default();
            for (&r, &mask) in available {
                ensure!(active(), "Expansion cancelled");
                out.set_mask(r, mask.intersect(self.mask(r)));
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
                let target = self.regions.entry(r).or_default();
                *target = target.union(*m);
            }
        } else if self.inverted {
            let mut common = limit.clone();
            common.clip(self);
            *self = common;
        } else {
            self.regions.retain(|&r, m| {
                *m = m.intersect(limit.mask(r));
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
    pub fn read(mut reader: impl BufRead) -> Result<Self> {
        let mut selection = Self::default();
        let mut line = String::new();
        let mut line_no = 0;
        let mut previous = None;
        let mut mask = &mut Mask::default();
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            line_no += 1;
            let s = line.trim_start_matches('\u{feff}').trim();
            if s.is_empty() {
                continue;
            }
            if line_no == 1 && s == "inverted" {
                selection.inverted = true;
                continue;
            }
            let (region, index) = csv_row(s, line_no)?;
            // Most CSVs group a region's chunks together. Enter the tree once
            // per run. Unsorted input can revisit any mask, including FULL.
            if previous != Some(region) {
                mask = selection.regions.entry(region).or_default();
                previous = Some(region);
            }
            if let Some(i) = index {
                mask.set(i, true);
            } else {
                *mask = Mask::FULL;
            }
        }
        Ok(selection)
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
            if *mask == Mask::FULL {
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
