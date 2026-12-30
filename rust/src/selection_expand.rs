use super::{Mask, Region, Selection};
use anyhow::{Result, ensure};
use std::{borrow::Borrow, collections::BTreeMap};

// Inclusive X coordinates, sorted and disjoint within each row.
type Span = (i32, i32);

#[derive(Default)]
struct Row {
    z: i32,
    spans: Vec<Span>,
}

// Buffer one horizontal strip of regions. Most masks are updated on
// 32 consecutive lines, but need just one insertion into the sorted result.
struct Output<'a, M> {
    available: Option<&'a BTreeMap<Region, M>>,
    // A small, finite destination can be much sparser than the grown discs.
    // Columns are already sorted because Region orders by X first.
    targets: Option<BTreeMap<i32, Vec<i32>>>,
    result: Selection,
    z: i32,
    columns: std::collections::HashMap<i32, Mask>,
}

fn merge(
    result: &mut Selection,
    available: Option<&BTreeMap<Region, impl Borrow<Mask>>>,
    region: Region,
    mut mask: Mask,
) {
    if let Some(available) = available {
        let Some(allowed) = available.get(&region) else {
            return;
        };
        mask = mask.intersect(*allowed.borrow());
    }
    if !mask.is_empty() {
        result.union_raw(region, mask);
    }
}

impl<M: Borrow<Mask>> Output<'_, M> {
    fn flush(&mut self) {
        // A gap in the input can retire rows in a different order. Merge
        // with any earlier strip at the same Z.
        for (x, mask) in self.columns.drain() {
            merge(&mut self.result, self.available, Region(x, self.z), mask);
        }
    }
}

impl Row {
    fn flush(&mut self, out: &mut Output<'_, impl Borrow<Mask>>) {
        if self.spans.is_empty() {
            return;
        }
        if out.z != self.z >> 5 {
            out.flush();
            out.z = self.z >> 5;
        }
        let shift = (self.z & 1) * 32;
        let word = ((self.z & 31) >> 1) as usize;
        let mut targets = out
            .targets
            .as_ref()
            .map(|rows| rows.get(&out.z).map_or(&[][..], Vec::as_slice));
        for (left, right) in self.spans.drain(..) {
            let mut write = |x: i32| {
                let start = (left - x * 32).max(0);
                let end = (right - x * 32).min(31);
                let bits = (u32::MAX << start) & (u32::MAX >> (31 - end));
                let mask = out.columns.entry(x).or_default();
                mask.0[word] |= (bits as u64) << shift;
            };
            let first = left >> 5;
            let last = right >> 5;
            if let Some(xs) = &mut targets {
                // Two disjoint spans can still hit the same region. Retire a
                // column only when the next span has moved beyond it.
                while xs.first().is_some_and(|&x| x < first) {
                    *xs = &xs[1..];
                }
                for &x in xs.iter().take_while(|&&x| x <= last) {
                    write(x);
                }
            } else {
                for x in first..=last {
                    write(x);
                }
            }
        }
    }

    fn include(&mut self, source: &[Span], dx: i32, max_gap: i32, scratch: &mut Vec<Span>) {
        let left = source[0].0 - dx;
        let right = source[source.len() - 1].1 + dx;
        if let &[(a, b)] = self.spans.as_slice()
            && a <= left
            && b >= right
        {
            return;
        }

        // Once the widest gap closes, even a stippled row is one run.
        let single = [(left, right)];
        let (source, dx) = if max_gap <= 2 * dx {
            (&single[..], 0)
        } else {
            (source, dx)
        };
        // Staggered rows can widen the same set of strips on the way
        // in, then contribute nothing once a closer row covers them.
        if self.spans.len() == source.len()
            && self
                .spans
                .iter()
                .zip(source)
                .all(|(&(a, b), &(x, y))| a <= x - dx && b >= y + dx)
        {
            return;
        }
        let mut old = self.spans.as_slice();
        scratch.clear();
        for &(start, end) in source {
            let left = start - dx;
            while let Some(&(a, b)) = old.first()
                && a < left
            {
                append(scratch, a, b);
                old = &old[1..];
            }
            append(scratch, left, end + dx);
        }
        for &(a, b) in old {
            append(scratch, a, b);
        }
        std::mem::swap(&mut self.spans, scratch);
    }
}

fn append(spans: &mut Vec<Span>, left: i32, right: i32) {
    if let Some(last) = spans.last_mut()
        && left <= last.1 + 1
    {
        last.1 = last.1.max(right);
    } else {
        spans.push((left, right));
    }
}

// At radius one the disc is a cross. Move entire masks at once even
// when every other chunk is selected.
fn grow_one(
    input: &Selection,
    available: Option<&BTreeMap<Region, impl Borrow<Mask>>>,
    active: impl Fn() -> bool,
) -> Result<Selection> {
    let mut out = Selection::default();
    let mut add = |region, mask: Mask| {
        if !mask.is_empty() {
            merge(&mut out, available, region, mask);
        }
    };

    // Each word holds two 32-bit rows. Exclude the first column before a
    // westward shift and after an eastward shift so rows never wrap.
    const FIRST: u64 = 0x0000_0001_0000_0001;
    for (&region, bits) in &input.regions {
        let Mask(words) = **bits;
        ensure!(active(), "Expansion cancelled");
        let Region(x, z) = region;
        let mut inside =
            words.map(|w| w | ((w & !FIRST) >> 1) | ((w << 1) & !FIRST) | w.rotate_left(32));
        // The rotation covers vertical neighbors within each word.
        // Copy bordering rows between consecutive words as well.
        for i in 1..16 {
            inside[i] |= words[i - 1] >> 32;
            inside[i - 1] |= words[i] << 32;
        }
        add(region, Mask(inside));

        // Only the four outer edges can affect neighboring regions.
        add(Region(x - 1, z), Mask(words.map(|w| (w & FIRST) << 31)));
        add(Region(x + 1, z), Mask(words.map(|w| (w >> 31) & FIRST)));
        let mut north = Mask::default();
        north.0[15] = words[0] << 32;
        add(Region(x, z - 1), north);
        let mut south = Mask::default();
        south.0[0] = words[15] >> 32;
        add(Region(x, z + 1), south);
    }
    Ok(out)
}

fn source_line(regions: &[(i32, &Mask)], line: usize, min_width: i32, spans: &mut Vec<Span>) {
    spans.clear();
    for &(rx, mask) in regions {
        let mut bits = (mask.0[line / 2] >> (32 * (line % 2))) as u32;
        while bits != 0 {
            let start = bits.trailing_zeros();
            let n = (bits >> start).trailing_ones();
            let left = rx * 32 + start as i32;
            append(spans, left - min_width, left + n as i32 - 1 + min_width);
            bits &= !((u32::MAX >> (32 - n)) << start);
        }
    }
}

pub(super) fn grow(
    input: &Selection,
    radius: i32,
    available: Option<&BTreeMap<Region, impl Borrow<Mask>>>,
    active: impl Fn() -> bool,
) -> Result<Selection> {
    // The farthest two slots in one region are 31 * sqrt(2) chunks
    // apart. At radius 44 one seed anywhere covers the entire region.
    // When every destination region has a seed, no row sweep is needed.
    if radius >= 44
        && let Some(allowed) = available
        && allowed.len() <= input.regions.len()
    {
        let mut covered = true;
        for (i, (r, mask)) in allowed.iter().enumerate() {
            if i % 256 == 0 {
                ensure!(active(), "Expansion cancelled");
            }
            if mask.borrow().is_empty() || input.regions.get(r).is_none_or(|m| m.is_empty()) {
                covered = false;
                break;
            }
        }
        if covered {
            return Ok(Selection {
                regions: allowed
                    .iter()
                    .map(|(&r, m)| (r, (*m.borrow()).into()))
                    .collect(),
                inverted: false,
            });
        }
    }
    if radius == 1 {
        return grow_one(input, available, active);
    }
    let mut rows = BTreeMap::<i32, Vec<(i32, &Mask)>>::new();
    for (i, (&Region(x, z), mask)) in input.regions.iter().enumerate() {
        if i % 1024 == 0 {
            ensure!(active(), "Expansion cancelled");
        }
        rows.entry(z).or_default().push((x, mask));
    }

    // Java uses a radius of r + 0.3. Preserve its boundary exactly in tenths.
    let widths: Vec<_> = (0..=radius)
        .map(|dz| (((10 * radius + 3).pow(2) - 100 * dz * dz) as u32).isqrt() as i32 / 10)
        .collect();
    // Even the top and bottom edges of a disc have this half-width.
    // Close those gaps once before visiting each destination row.
    let min_width = widths[radius as usize];
    // A source line can only reach 2r+1 consecutive destination lines. A
    // different Z in the same slot proves the old row can never change again.
    let height = 2 * radius + 1;
    let mut band: Vec<_> = (0..height).map(|_| Row::default()).collect();
    // Never index a large world for a small search. A radius smaller
    // than a region can only touch the immediately adjacent regions.
    let mut out = Output {
        available,
        targets: None,
        result: Selection::default(),
        z: 0,
        columns: Default::default(),
    };
    if let Some(allowed) = available
        && radius >= 32
        && allowed.len() <= input.regions.len().saturating_mul(4)
    {
        let mut targets = BTreeMap::<i32, Vec<i32>>::new();
        for (i, &Region(x, z)) in allowed.keys().enumerate() {
            if i % 1024 == 0 {
                ensure!(active(), "Expansion cancelled");
            }
            targets.entry(z).or_default().push(x);
        }
        out.targets = Some(targets);
    }
    let mut scratch = Vec::new();
    let mut expand_rows = |first: i32, last: i32, spans: &[Span]| -> Result<()> {
        let max_gap = spans
            .windows(2)
            .map(|pair| pair[1].0 - pair[0].1 - 1)
            .max()
            .unwrap_or(0);
        // For identical consecutive rows, the closest one gives the widest
        // disc at every destination. Sweep the whole strip just once.
        for z in first - radius..=last + radius {
            ensure!(active(), "Expansion cancelled");
            let row = &mut band[z.rem_euclid(height) as usize];
            if row.z != z {
                row.flush(&mut out);
                row.z = z;
            }
            let dz = z.abs_diff(z.clamp(first, last)) as usize;
            row.include(spans, widths[dz] - min_width, max_gap, &mut scratch);
        }
        Ok(())
    };

    let mut pending = Vec::new();
    let mut spans = Vec::new();
    let (mut first, mut last) = (0, 0);
    for (rz, regions) in rows {
        for line in 0..32 {
            ensure!(active(), "Expansion cancelled");
            source_line(&regions, line, min_width, &mut spans);
            if spans.is_empty() {
                continue;
            }
            let z = rz * 32 + line as i32;
            if last + 1 == z && pending == spans {
                last = z;
                continue;
            }
            if !pending.is_empty() {
                expand_rows(first, last, &pending)?;
            }
            std::mem::swap(&mut pending, &mut spans);
            first = z;
            last = z;
        }
    }
    if !pending.is_empty() {
        expand_rows(first, last, &pending)?;
    }
    for row in &mut band {
        ensure!(active(), "Expansion cancelled");
        row.flush(&mut out);
    }
    out.flush();
    Ok(out.result)
}
