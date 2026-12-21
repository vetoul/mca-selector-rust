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

        let mut parts = [Self::default(); 4];
        for (i, pair) in self.0.into_iter().enumerate() {
            if pair == 0 {
                continue;
            }
            for half in 0..2 {
                let row = (pair >> (half * 32)) as u32;
                let moved = u64::from(row) << sx;
                let z = i * 2 + half + sz;
                let left = (z >> 5) * 2;
                let word = (z & 31) / 2;
                let shift = (z & 1) * 32;
                parts[left].0[word] |= (moved & 0xffff_ffff) << shift;
                parts[left + 1].0[word] |= (moved >> 32) << shift;
            }
        }
        for (index, part) in parts.into_iter().enumerate() {
            if !part.is_empty() {
                visit(
                    Region(base.0 + (index & 1) as i32, base.1 + (index >> 1) as i32),
                    part,
                );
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
            self = self.expand(radius)?;
            if let Some(scope) = limit {
                self.clip(scope);
            }
        }
        Ok(self)
    }

    pub fn expand(&self, radius: i32) -> Result<Self> {
        self.expand_while(radius, || true)
    }
    pub fn expand_while(&self, radius: i32, active: impl Fn() -> bool) -> Result<Self> {
        ensure!(active(), "Expansion cancelled");
        if radius == 0 {
            return Ok(self.clone());
        }
        ensure!(
            !self.inverted && (1..=128).contains(&radius),
            "expected a non-inverted selection and radius 1..128"
        );
        let mut out = Self::default();
        let widths: Vec<_> = (0..=radius)
            .map(|dz| (((10 * radius + 3).pow(2) - 100 * dz * dz) as u32).isqrt() as i32 / 10)
            .collect();
        // Process one row of regions at a time. Runs with overlapping discs
        // collapse to a single span, independent of the number of filled chunks.
        let mut rows = BTreeMap::<i32, Vec<(i32, Mask)>>::new();
        for (&Region(x, z), &m) in &self.regions {
            rows.entry(z).or_default().push((x, m));
        }
        let mut spans: Vec<(i32, i32)> = Vec::new();
        for (rz, regions) in rows {
            for line in 0..32 {
                ensure!(active(), "Expansion cancelled");
                spans.clear();
                for &(rx, mask) in &regions {
                    let mut row = (mask.0[line / 2] >> (32 * (line % 2))) as u32;
                    while row != 0 {
                        let start = row.trailing_zeros();
                        let n = (row >> start).trailing_ones();
                        let a = rx * 32 + start as i32;
                        let b = a + n as i32 - 1;
                        if let Some(last) = spans.last_mut()
                            && last.1 + 1 == a
                        {
                            last.1 = b;
                        } else {
                            spans.push((a, b));
                        }
                        row &= !((u32::MAX >> (32 - n)) << start);
                    }
                }
                let Some(&(first, last)) = spans.first() else {
                    continue;
                };
                for dz in -radius..=radius {
                    let z = rz * 32 + line as i32 + dz;
                    let dx = widths[dz.unsigned_abs() as usize];
                    let (mut begin, mut end) = (first - dx, last + dx);
                    for &(a, b) in &spans[1..] {
                        if a - dx > end + 1 {
                            out.fill_span(begin, end, z);
                            begin = a - dx;
                        }
                        end = b + dx;
                    }
                    out.fill_span(begin, end, z);
                }
            }
        }
        Ok(out)
    }
    fn fill_span(&mut self, left: i32, right: i32, z: i32) {
        let shift = (z & 1) * 32;
        for x in (left >> 5)..=(right >> 5) {
            let start = (left - x * 32).max(0);
            let end = (right - x * 32).min(31);
            let bits = (u32::MAX << start) & (u32::MAX >> (31 - end));
            let row = self.regions.entry(Region(x, z >> 5)).or_default();
            row.0[((z & 31) >> 1) as usize] |= (bits as u64) << shift;
        }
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
