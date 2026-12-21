//! Keep one compressed column for the open desktop world. Never reuse results
//! across reloads or run a wider scan just to populate this index.
use super::syntax::STATUS_NAMES;
use super::{Expr, Mask, Op, Phase, Progress, Query, Region, Selection, Test, World};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::mem::size_of_val;
use std::sync::{Arc, Mutex, Weak};

// Two codes per known stage distinguish the bare and namespaced forms.
// Code zero groups missing and custom values. Never index a query that
// would have to distinguish them.
const _: () = assert!(2 * STATUS_NAMES.len() < u64::BITS as usize);

fn bare_code(name: &str) -> Option<i64> {
    STATUS_NAMES
        .iter()
        .position(|&s| s == name)
        .map(|i| 2 * i as i64 + 1)
}

pub(super) fn status_code(name: &str) -> Option<i64> {
    let bare = super::short(name);
    Some(bare_code(bare)? + i64::from(name != bare))
}

/// A bit per stored code. Compile the match once for direct scans and cached rows.
pub(super) struct Stages(u64);

impl Stages {
    pub(super) fn single(op: Op, name: &str, exact: bool) -> Option<Self> {
        let bits = if exact {
            1u64 << status_code(name)?
        } else {
            0b11u64 << bare_code(name)?
        };
        Some(Self(if op == Op::Eq { bits } else { !bits }))
    }

    pub(super) fn aliases(op: Op, names: &[String]) -> Option<Self> {
        if !names.iter().all(|n| bare_code(n).is_some()) {
            return None;
        }
        let includes = |name: &str| op.names(names, |n| n == name, || names.len() == 1);
        let mut bits = u64::from(includes(""));
        for (i, stage) in STATUS_NAMES.iter().enumerate() {
            if includes(stage) {
                bits |= 0b11 << (2 * i + 1);
            }
        }
        Some(Self(bits))
    }

    pub(super) fn matches(&self, code: i64) -> bool {
        self.0 & (1 << code) != 0
    }
}

const LIMIT: usize = 32 * 1024 * 1024;
type Row = [i64; 1024];

#[derive(Default)]
pub struct FilterIndex {
    saved: Mutex<Option<Arc<Snapshot>>>,
}

struct Snapshot {
    world: Weak<World>,
    field: String,
    data: Data,
}

struct Data {
    rows: Vec<(Region, Column)>,
    bytes: usize,
}

// Offsets are relative to the smallest occupied value. The representation
// is lossless, even for the full signed i64 range and negative positions.
enum Column {
    Constant(i64),
    Bytes(i64, Box<[u8]>),
    Shorts(i64, Box<[u16]>),
    Ints(i64, Box<[u32]>),
    Full(Box<[i64]>),
}

impl Column {
    // Values follow the world's immutable occupancy mask in ascending slot
    // order. A restricted search uses the same mask to map offsets back to
    // slots. Never use the restricted mask to compute those offsets.
    fn pack(mask: Mask, row: Box<Row>) -> Self {
        let (mut low, mut high) = (i64::MAX, i64::MIN);
        for i in mask.indices() {
            low = low.min(row[i]);
            high = high.max(row[i]);
        }
        if mask.is_empty() || low == high {
            return Self::Constant(low);
        }
        fn packed<T>(mask: Mask, value: impl Fn(usize) -> T) -> Box<[T]> {
            if mask == Mask::FULL {
                return Box::new(std::array::from_fn::<_, 1024, _>(value));
            }
            let mut entries = Vec::with_capacity(mask.len() as usize);
            entries.extend(mask.indices().map(value));
            entries.into_boxed_slice()
        }
        let delta = |i: usize| row[i].wrapping_sub(low);
        match high.abs_diff(low) {
            ..=255 => Self::Bytes(low, packed(mask, |i| delta(i) as u8)),
            256..=65535 => Self::Shorts(low, packed(mask, |i| delta(i) as u16)),
            65536..=4294967295 => Self::Ints(low, packed(mask, |i| delta(i) as u32)),
            _ if mask == Mask::FULL => Self::Full(row),
            _ => Self::Full(packed(mask, |i| row[i])),
        }
    }

    fn heap_bytes(&self) -> usize {
        match self {
            Self::Constant(_) => 0,
            Self::Bytes(_, row) => size_of_val(row.as_ref()),
            Self::Shorts(_, row) => size_of_val(row.as_ref()),
            Self::Ints(_, row) => size_of_val(row.as_ref()),
            Self::Full(row) => size_of_val(row.as_ref()),
        }
    }

    /// Combine the comparisons as masks. Only undecided slots need the
    /// second operand, and NOT can never include a hole or leave the limit.
    fn evaluate(&self, occupied: Mask, active: Mask, expr: &Expr) -> Mask {
        if active.is_empty() {
            return active;
        }
        match expr {
            Expr::Test(_, Test::Number(_, op, value)) => self.select(occupied, active, *op, *value),
            Expr::Test(_, Test::Stages(stages)) => {
                self.matching(occupied, active, |v| stages.matches(v))
            }
            Expr::And(a, b) => {
                let left = self.evaluate(occupied, active, a);
                self.evaluate(occupied, left, b)
            }
            Expr::Or(a, b) => {
                let left = self.evaluate(occupied, active, a);
                let right = self.evaluate(occupied, active.intersect(left.inverted()), b);
                Mask(std::array::from_fn(|i| left.0[i] | right.0[i]))
            }
            Expr::Not(inner) => active.intersect(self.evaluate(occupied, active, inner).inverted()),
            _ => unreachable!("only validated numeric predicates use a column"),
        }
    }

    fn select(&self, occupied: Mask, active: Mask, op: Op, threshold: i64) -> Mask {
        self.matching(occupied, active, |v| op.compare(v, threshold))
    }

    fn matching(&self, occupied: Mask, active: Mask, matches: impl Fn(i64) -> bool) -> Mask {
        debug_assert_eq!(active.intersect(occupied), active);
        if active.is_empty() {
            return active;
        }
        fn collect(
            occupied: Mask,
            active: Mask,
            matches: impl Fn(i64) -> bool,
            value: impl Fn(usize) -> i64,
        ) -> Mask {
            let mut result = Mask::default();
            if active == Mask::FULL {
                // Each word is independent. Accumulate it in a register
                // instead of updating the result array 1,024 times.
                for (i, word) in result.0.iter_mut().enumerate() {
                    let mut hits = 0;
                    for bit in 0..64 {
                        hits |= u64::from(matches(value(i * 64 + bit))) << bit;
                    }
                    *word = hits;
                }
            } else if occupied == Mask::FULL {
                for i in active.indices() {
                    result.set(i, matches(value(i)));
                }
            } else if active == occupied {
                let mut offset = 0;
                for (word, mut bits) in result.0.iter_mut().zip(occupied.0) {
                    let mut hits = 0;
                    while bits != 0 {
                        let bit = bits.isolate_lowest_one();
                        if matches(value(offset)) {
                            hits |= bit;
                        }
                        offset += 1;
                        bits &= bits - 1;
                    }
                    *word = hits;
                }
            } else {
                // Rank within a 64-slot word lets small selections skip
                // unrelated values while retaining the original offsets.
                let mut base = 0;
                for (word, (&all, mut bits)) in occupied.0.iter().zip(active.0).enumerate() {
                    while bits != 0 {
                        let bit = bits.isolate_lowest_one();
                        let offset = base + (all & (bit - 1)).count_ones() as usize;
                        if matches(value(offset)) {
                            result.0[word] |= bit;
                        }
                        bits &= bits - 1;
                    }
                    base += all.count_ones() as usize;
                }
            }
            result
        }
        match self {
            Self::Constant(v) => {
                if matches(*v) {
                    active
                } else {
                    Mask::default()
                }
            }
            Self::Bytes(base, row) => {
                collect(occupied, active, matches, |i| *base + i64::from(row[i]))
            }
            Self::Shorts(base, row) => {
                collect(occupied, active, matches, |i| *base + i64::from(row[i]))
            }
            Self::Ints(base, row) => {
                collect(occupied, active, matches, |i| *base + i64::from(row[i]))
            }
            Self::Full(row) => collect(occupied, active, matches, |i| row[i]),
        }
    }
}

/// Verify the entire expression before reading a column. In particular,
/// a mixed-layer codec mismatch has no numeric ordering. Ordered codec
/// comparisons use the terrain header directly and must bypass the index.
fn indexed_field(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Test(Phase::Header | Phase::Metadata | Phase::Counts, Test::Number(field, ..)) => {
            Some(field)
        }
        Expr::Test(Phase::Metadata, Test::Stages(_)) => Some("status"),
        Expr::Test(Phase::Compression, Test::Number(field, Op::Eq | Op::Ne, _)) => Some(field),
        Expr::And(a, b) | Expr::Or(a, b) => {
            let field = indexed_field(a)?;
            (field == indexed_field(b)?).then_some(field)
        }
        Expr::Not(inner) => indexed_field(inner),
        _ => None,
    }
}

pub(super) struct Capture<'a> {
    pub field: &'a str,
    expr: &'a Expr,
    data: Mutex<Option<Data>>,
}
impl Capture<'_> {
    pub fn add(&self, region: Region, mask: Mask, row: Box<Row>) -> Mask {
        let packed = Column::pack(mask, row);
        let selected = packed.evaluate(mask, mask, self.expr);
        let mut guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(data) = guard.as_mut() {
            data.bytes += packed.heap_bytes();
            if data.bytes > LIMIT {
                // Keep the actual query running even if the index cannot fit.
                *guard = None;
            } else {
                data.rows.push((region, packed));
            }
        }
        selected
    }
}

impl FilterIndex {
    pub fn clear(&self) {
        *self.saved.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    pub fn bytes(&self) -> usize {
        self.saved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, |s| s.data.bytes)
    }

    /// An index is only used for adjusting a selection. Direct export and
    /// trim queries continue to use Query::run_with_progress.
    pub fn select(
        &self,
        query: &Query,
        world: &Arc<World>,
        limit: Option<&Selection>,
        progress: &Progress,
    ) -> Result<Selection> {
        let Some(field) = indexed_field(&query.expr) else {
            return query.run_with_progress(world, limit, progress);
        };
        let check = || {
            ensure!(!progress.cancelled(), "Filter cancelled");
            Ok(())
        };
        check()?;
        let owner = Arc::downgrade(world);
        let snapshot = self.saved.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(saved) = snapshot
            && owner.ptr_eq(&saved.world)
            && saved.field == field
        {
            progress
                .indexed
                .store(true, std::sync::atomic::Ordering::Relaxed);
            let hits = saved
                .data
                .rows
                .par_iter()
                .map(|(region, column)| -> Result<_> {
                    check()?;
                    let occupied = world.regions[region];
                    let mut mask = occupied;
                    if let Some(only) = limit {
                        mask = mask.intersect(only.mask(*region));
                    }
                    let selected = column.evaluate(occupied, mask, &query.expr);
                    progress.finish_region();
                    Ok((*region, selected))
                })
                .collect::<Result<Vec<_>>>()?;
            // Empty region files have no column.
            for _ in hits.len()..world.regions.len() {
                progress.finish_region();
            }
            world.check_revision_while(check)?;
            check()?;
            return Ok(Selection {
                inverted: false,
                regions: hits
                    .into_iter()
                    .filter(|(_, mask)| !mask.is_empty())
                    .collect(),
            });
        }

        let bytes = world
            .regions
            .len()
            .saturating_mul(size_of::<(Region, Column)>());
        if limit.is_some() || bytes > LIMIT {
            return query.run_with_progress(world, limit, progress);
        }
        // Release the old field before allocating the next one.
        self.clear();
        let capture = Capture {
            field,
            expr: &query.expr,
            data: Mutex::new(Some(Data {
                rows: Vec::with_capacity(world.regions.len()),
                bytes,
            })),
        };
        let result = query.run_inner(world, None, false, Some(progress), Some(&capture))?;
        world.check_revision_while(check)?;
        check()?;
        if let Some(data) = capture.data.into_inner().unwrap_or_else(|e| e.into_inner()) {
            *self.saved.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(Snapshot {
                world: owner,
                field: field.to_owned(),
                data,
            }));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_stage_distinguishes_bare_and_namespaced_spellings() {
        let mut stored = vec!["mod:full".to_string()];
        for stage in STATUS_NAMES {
            stored.extend([stage.to_string(), format!("minecraft:{stage}")]);
        }
        for (i, name) in stored.iter().enumerate() {
            assert_eq!(status_code(name).unwrap_or(0), i as i64);
            for op in [Op::Eq, Op::Ne] {
                for exact in [false, true] {
                    let target = if exact {
                        name
                    } else {
                        super::super::short(name)
                    };
                    let set = Stages::single(op, target, exact);
                    if i == 0 {
                        assert!(set.is_none());
                        continue;
                    }
                    let set = set.unwrap();
                    for (code, raw) in stored.iter().enumerate() {
                        let value = if exact { raw } else { super::super::short(raw) };
                        assert_eq!(
                            set.matches(code as i64),
                            (op == Op::Eq) == (value == target)
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn packed_columns_preserve_signed_extremes_and_holes() {
        for (low, high, bytes) in [
            (i64::MIN, i64::MIN, 0),
            (i64::MAX - 255, i64::MAX, 2),
            (-129, 127, 4),
            (i64::MIN, i64::MIN + 65535, 4),
            (-32768, 32768, 8),
            (-2147483648, 2147483647, 8),
            (i64::MIN, i64::MAX, 16),
        ] {
            let mut row = Box::new([0; 1024]);
            let mut mask = Mask::default();
            mask.set(0, true);
            mask.set(1023, true);
            row[0] = low;
            row[1023] = high;
            let column = Column::pack(mask, row);
            assert_eq!(column.heap_bytes(), bytes);
            for op in [Op::Eq, Op::Ne, Op::Gt, Op::Ge, Op::Lt, Op::Le] {
                for threshold in [low, high, 0] {
                    let mut expected = Mask::default();
                    expected.set(0, op.compare(low, threshold));
                    expected.set(1023, op.compare(high, threshold));
                    assert_eq!(column.select(mask, mask, op, threshold), expected);
                    for slot in [0, 1023] {
                        let mut subset = Mask::default();
                        subset.set(slot, true);
                        assert_eq!(
                            column.select(mask, subset, op, threshold),
                            expected.intersect(subset)
                        );
                    }
                }
            }
        }
    }

    /// Exercise only column storage and evaluation. Region reads, metadata
    /// checks and allocation of the output selection are outside this timing.
    #[test]
    #[ignore = "In-memory numeric index benchmark"]
    fn measure_column_layout() {
        use std::{hint::black_box, time::Instant};
        for stride in [1usize, 4, 16, 64] {
            let mut mask = Mask::default();
            for slot in (stride - 1..1024).step_by(stride) {
                mask.set(slot, true);
            }
            let count = 1024 * stride;
            let rows: Vec<_> = (0..count)
                .map(|n| {
                    let r = Region(n as i32, 0);
                    let row = Box::new(std::array::from_fn(|slot| {
                        ((n * 193 + slot * 317) % 12000) as i64
                    }));
                    (r, Column::pack(mask, row))
                })
                .collect();
            let bytes = std::mem::size_of_val(rows.as_slice())
                + rows.iter().map(|(_, c)| c.heap_bytes()).sum::<usize>();
            let mut times = Vec::new();
            let mut checks = 0;
            for k in 0..13 {
                let threshold = 700 + k * 830;
                let start = Instant::now();
                let hits: u32 = black_box(&rows)
                    .iter()
                    .map(|(_, column)| column.select(mask, mask, Op::Lt, threshold).len())
                    .sum();
                let ms = start.elapsed().as_secs_f64() * 1000.;
                if k >= 2 {
                    times.push(ms);
                }
                let expected: u32 = (0..count)
                    .map(|n| {
                        (stride - 1..1024)
                            .step_by(stride)
                            .filter(|slot| ((n * 193 + slot * 317) % 12000) < threshold as usize)
                            .count() as u32
                    })
                    .sum();
                assert_eq!(hits, expected);
                checks += hits;
            }
            times.sort_by(f64::total_cmp);
            eprintln!(
                "occupied={} regions={count} bytes={bytes} fits={} matches={checks} median_ms={:.3}",
                mask.len(),
                bytes <= LIMIT,
                times[times.len() / 2]
            );
        }
    }

    #[test]
    fn budget_overflow_discards_all_rows() {
        let capture = Capture {
            field: "lastupdate",
            expr: &Expr::Test(
                Phase::Metadata,
                Test::Number("lastupdate".into(), Op::Lt, 5),
            ),
            data: Mutex::new(Some(Data {
                rows: Vec::new(),
                bytes: LIMIT - 10,
            })),
        };
        let mut row = Box::new([0; 1024]);
        row[0] = 9;
        let hits = capture.add(Region(0, 0), Mask::FULL, row);
        assert_eq!(hits.len(), 1023);
        assert!(!hits.contains(0));
        assert!(capture.data.into_inner().unwrap().is_none());
    }
}
