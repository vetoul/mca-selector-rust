//! Keep recent compressed columns for the open desktop world. Never reuse results
//! across reloads or run a wider scan just to populate this index.
use super::columns::{Decoded, matching_flags};
use super::syntax::STATUS_NAMES;
use super::{Expr, Mask, Op, Phase, Progress, Query, Region, Selection, Test, World};
use anyhow::{Result, ensure};
use rayon::prelude::*;
use std::mem::size_of_val;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

// Two codes per known stage distinguish the bare and namespaced forms.
// Code zero groups missing and custom values. Never index a query that
// would have to distinguish them.
const _: () = assert!(2 * STATUS_NAMES.len() < u64::BITS as usize);

fn bare_code(name: &str) -> Option<u8> {
    STATUS_NAMES
        .iter()
        .position(|&s| s == name)
        .map(|i| 2 * i as u8 + 1)
}

pub(super) fn status_code(name: &str) -> Option<u8> {
    let bare = super::short(name);
    Some(bare_code(bare)? + u8::from(name != bare))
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
const SLOT_BITS: u32 = 10;
pub(super) type Row = [i64; 1 << SLOT_BITS];

#[derive(Default)]
pub struct FilterIndex {
    saved: Mutex<Columns>,
    cache_root: Option<std::path::PathBuf>,
}

// There are fewer than twenty eligible fields. Keep the most recently
// used at the end so pressure from a new field evicts old ones first.
#[derive(Default)]
struct Columns {
    world: Weak<World>,
    axes_verified: bool,
    entries: Vec<Arc<Snapshot>>,
    bytes: usize,
}

struct Snapshot {
    field: String,
    data: Data,
}

impl Columns {
    fn for_world(&mut self, world: &Weak<World>) {
        if !self.world.ptr_eq(world) {
            *self = Self {
                world: world.clone(),
                ..Self::default()
            };
        }
    }

    fn acquire(&mut self, fields: &[&str]) -> Option<Vec<Arc<Snapshot>>> {
        // A partial hit cannot answer the query. Leave recency unchanged.
        let inputs = fields
            .iter()
            .map(|name| {
                self.entries
                    .iter()
                    .find(|entry| entry.field == *name)
                    .cloned()
            })
            .collect::<Option<Vec<_>>>()?;
        self.entries
            .retain(|entry| !fields.contains(&entry.field.as_str()));
        self.entries.extend(inputs.iter().cloned());
        Some(inputs)
    }

    fn reserve(&mut self, bytes: usize) {
        debug_assert!(bytes <= LIMIT);
        while self.bytes > LIMIT - bytes {
            self.bytes -= self.entries.remove(0).data.bytes;
        }
    }

    fn publish(&mut self, world: &Weak<World>, field: &str, data: Data) {
        // A reload, clear or concurrent completion can supersede a scan.
        if self.world.ptr_eq(world) && !self.entries.iter().any(|e| e.field == field) {
            self.reserve(data.bytes);
            self.bytes += data.bytes;
            self.entries.push(Arc::new(Snapshot {
                field: field.to_owned(),
                data,
            }));
        }
    }
}

struct Data {
    rows: Vec<(Region, Column)>,
    bytes: usize,
}

// Offsets are relative to the smallest occupied value. The representation
// is lossless, even for the full signed i64 range and negative positions.
enum Column {
    Absent,
    // Only mixed regions pay for a presence mask. Pack the values against
    // that mask so a missing field never widens a column or compares true.
    Partial(Box<(Mask, Column)>),
    Constant(i64),
    // One bit per absolute slot chooses between two actual values. The
    // active mask excludes holes, including fields missing from a chunk.
    Pair([i64; 2], Box<Mask>),
    // Store the origin only after checking every occupied TAG_Int against
    // its slot. The terrain header alone cannot answer an NBT predicate.
    X(i64),
    Z(i64),
    // Low ten bits hold the absolute slot, the rest hold its nonzero value.
    // All other present slots are zero. Partial still handles missing fields.
    Sparse16(Box<[u16]>),
    Sparse32(Box<[u32]>),
    Sparse64(Box<[u64]>),
    Bytes(i64, Box<[u8]>),
    Shorts(i64, Box<[u16]>),
    Ints(i64, Box<[u32]>),
    Full(Box<[i64]>),
}

impl Column {
    const MAX_SPARSE_FULL: usize = 128;

    // Full regions need no preliminary min/max pass if the first two
    // distinct values account for every slot. Reuse this path for the
    // cached stage bytes without expanding them to i64.
    fn full<T: Copy + Eq + Into<i64>>(row: &[T; 1024]) -> Option<Self> {
        let first = row[0];
        let Some(&second) = row.iter().find(|&&v| v != first) else {
            return Some(Self::Constant(first.into()));
        };
        // A varied activity row will usually fail on the third slot.
        if row[2] != first && row[2] != second {
            return None;
        }
        let mut bits = Mask::default();
        for (word, chunk) in bits.0.iter_mut().zip(row.as_chunks::<64>().0) {
            let mut ones = 0;
            let mut valid = true;
            for (i, &value) in chunk.iter().enumerate() {
                let set = value == second;
                valid &= set | (value == first);
                ones |= u64::from(set) << i;
            }
            if !valid {
                return None;
            }
            *word = ones;
        }
        let (first, second) = (first.into(), second.into());
        // A short list of nonzero slots can still beat the absolute mask.
        if first.min(second) == 0 {
            let set = if first == 0 { bits } else { bits.inverted() };
            let high = first.max(second) as u64;
            let len = set.len() as usize;
            let width = Self::sparse_width(high);
            if width != 0 && len * width < size_of::<Mask>() {
                return Some(Self::sparse(set, len, width, |_| high));
            }
        }
        Some(Self::Pair([first, second], Box::new(bits)))
    }

    // Zero means the slot and value cannot share a u64.
    fn sparse_width(high: u64) -> usize {
        if high <= u64::from(u16::MAX >> SLOT_BITS) {
            2
        } else if high <= u64::from(u32::MAX >> SLOT_BITS) {
            4
        } else if high <= u64::MAX >> SLOT_BITS {
            8
        } else {
            0
        }
    }

    fn sparse(mask: Mask, len: usize, width: usize, value: impl Fn(usize) -> u64) -> Self {
        let entries = mask.indices().filter_map(|i| {
            let v = value(i);
            (v != 0).then_some((v << SLOT_BITS) | i as u64)
        });
        fn collect<T>(entries: impl Iterator<Item = T>, len: usize) -> Box<[T]> {
            let mut values = Vec::with_capacity(len);
            values.extend(entries);
            values.into_boxed_slice()
        }
        match width {
            2 => Self::Sparse16(collect(entries.map(|n| n as u16), len)),
            4 => Self::Sparse32(collect(entries.map(|n| n as u32), len)),
            8 => Self::Sparse64(collect(entries, len)),
            _ => unreachable!("invalid sparse width"),
        }
    }

    // Dense offsets count present slots in the original mask. Sparse
    // entries carry their own slot. Neither uses the search limit.
    fn pack(mask: Mask, row: Box<Row>) -> Self {
        fn visit(mask: Mask, f: impl FnMut(usize)) {
            if mask == Mask::FULL {
                (0..1024).for_each(f);
            } else {
                mask.indices().for_each(f);
            }
        }
        if mask == Mask::FULL
            && let Some(column) = Self::full(&row)
        {
            return column;
        }
        let (mut low, mut high) = (i64::MAX, i64::MIN);
        let mut nonzero = 0;
        visit(mask, |i| {
            nonzero += usize::from(row[i] != 0);
            low = low.min(row[i]);
            high = high.max(row[i]);
        });
        if mask.is_empty() || low == high {
            return Self::Constant(low);
        }
        let len = mask.len() as usize;
        // Below 25% even a four-byte entry beats a dense byte per slot.
        // Eight-byte entries replace at least four bytes per slot. Full
        // regions allow direct lookup, so cap their lists at 128 entries
        // to keep searches inside small selections fast.
        let sparse_enough = if mask == Mask::FULL {
            nonzero <= Self::MAX_SPARSE_FULL
        } else {
            nonzero * 4 < len
        };
        let sparse_width = if low == 0 && sparse_enough {
            Self::sparse_width(high as u64)
        } else {
            0
        };
        fn packed<T>(mask: Mask, value: impl Fn(usize) -> T) -> Box<[T]> {
            if mask == Mask::FULL {
                return Box::new(std::array::from_fn::<_, 1024, _>(value));
            }
            let mut entries = Vec::with_capacity(mask.len() as usize);
            entries.extend(mask.indices().map(value));
            entries.into_boxed_slice()
        }
        let span = high.abs_diff(low);
        let width = match span {
            ..=255 => 1,
            256..=65535 => 2,
            65536..=4294967295 => 4,
            _ => 8,
        };
        if mask != Mask::FULL
            && len * width >= size_of::<Mask>()
            && (sparse_width == 0 || nonzero * sparse_width >= size_of::<Mask>())
        {
            let mut bits = Mask::default();
            if mask.indices().all(|slot| {
                bits.set(slot, row[slot] == high);
                row[slot] == low || row[slot] == high
            }) {
                return Self::Pair([low, high], Box::new(bits));
            }
        }
        if sparse_width != 0 {
            return Self::sparse(mask, nonzero, sparse_width, |i| row[i] as u64);
        }
        let delta = |i: usize| row[i].wrapping_sub(low);
        match width {
            1 => Self::Bytes(low, packed(mask, |i| delta(i) as u8)),
            2 => Self::Shorts(low, packed(mask, |i| delta(i) as u16)),
            4 => Self::Ints(low, packed(mask, |i| delta(i) as u32)),
            _ if mask == Mask::FULL => Self::Full(row),
            _ => Self::Full(packed(mask, |i| row[i])),
        }
    }

    fn from_cache(
        cached: &mut Decoded,
        name: &str,
        region: Region,
        occupied: Mask,
    ) -> Option<Self> {
        if name == "lightpopulated" {
            let ones = cached.light.take()?;
            return Some(if ones.is_empty() {
                Self::Constant(0)
            } else if *ones == occupied {
                Self::Constant(1)
            } else {
                Self::Pair([0, 1], ones)
            });
        }
        // On a full region the slot numbers already are dense offsets.
        // Reuse the original bytes for varied dense status rows.
        if name == "status" && occupied == Mask::FULL {
            let codes = cached.status.as_ref()?;
            if let Some(column) = Self::full(codes) {
                cached.status = None;
                return Some(column);
            }
            if !codes.contains(&0)
                || codes.iter().filter(|&&code| code != 0).count() > Self::MAX_SPARSE_FULL
            {
                return Some(Self::Bytes(0, cached.status.take()?));
            }
        }
        let (row, missing) = cached.take(name)?;
        Some(Self::pack_present(name, region, occupied, missing, row))
    }

    fn pack_present(
        field: &str,
        region: Region,
        occupied: Mask,
        missing: Mask,
        row: Box<Row>,
    ) -> Self {
        let present = occupied.intersect(missing.inverted());
        if present.is_empty() {
            return Self::Absent;
        }
        let column = match field {
            "xpos"
                if present
                    .indices()
                    .all(|i| row[i] == i64::from(region.chunk(i).0)) =>
            {
                Self::X(i64::from(region.chunk(0).0))
            }
            "zpos"
                if present
                    .indices()
                    .all(|i| row[i] == i64::from(region.chunk(i).1)) =>
            {
                Self::Z(i64::from(region.chunk(0).1))
            }
            _ => Self::pack(present, row),
        };
        if present == occupied {
            column
        } else {
            Self::Partial(Box::new((present, column)))
        }
    }

    fn heap_bytes(&self) -> usize {
        match self {
            Self::Absent => 0,
            Self::Partial(data) => size_of_val(data.as_ref()) + data.1.heap_bytes(),
            Self::Constant(_) | Self::X(_) | Self::Z(_) => 0,
            Self::Pair(_, ones) => size_of_val(ones.as_ref()),
            Self::Sparse16(row) => size_of_val(row.as_ref()),
            Self::Sparse32(row) => size_of_val(row.as_ref()),
            Self::Sparse64(row) => size_of_val(row.as_ref()),
            Self::Bytes(_, row) => size_of_val(row.as_ref()),
            Self::Shorts(_, row) => size_of_val(row.as_ref()),
            Self::Ints(_, row) => size_of_val(row.as_ref()),
            Self::Full(row) => size_of_val(row.as_ref()),
        }
    }

    /// Combine the comparisons as masks. Only undecided slots need the
    /// second operand, and NOT can never include a hole or leave the limit.
    fn evaluate<'a>(
        region: Region,
        occupied: Mask,
        active: Mask,
        expr: &Expr,
        column: &impl Fn(&str) -> &'a Self,
    ) -> Mask {
        let mut unavailable = Mask::default();
        let hits = Self::evaluate_inner(region, occupied, active, expr, column, &mut unavailable);
        hits.intersect(unavailable.inverted())
    }

    fn evaluate_inner<'a>(
        region: Region,
        occupied: Mask,
        active: Mask,
        expr: &Expr,
        column: &impl Fn(&str) -> &'a Self,
        unavailable: &mut Mask,
    ) -> Mask {
        if active.is_empty() {
            return active;
        }
        match expr {
            // Position leaves need only the occupied slots and the current
            // query. Its CSV or player snapshot is never part of a column.
            Expr::Test(Phase::Position, _) => expr.positions(region, occupied, active).0,
            Expr::Test(_, Test::Number(name, op, value)) => {
                let values = column(name);
                // Only reached predicates can invalidate the current slot.
                // Keep the exclusion outside NOT, just as in a direct scan.
                if matches!(name.as_str(), "#entities" | "#protoentities") {
                    let missing = match values {
                        Self::Absent => active,
                        Self::Partial(data) => active.intersect(data.0.inverted()),
                        _ => Mask::default(),
                    };
                    *unavailable = unavailable.union(missing);
                }
                values.select(occupied, active, *op, *value)
            }
            Expr::Test(_, Test::Stages(stages)) => {
                column("status").matching(occupied, active, |v| stages.matches(v))
            }
            Expr::And(a, b) => {
                let left = Self::evaluate_inner(region, occupied, active, a, column, unavailable);
                Self::evaluate_inner(region, occupied, left, b, column, unavailable)
            }
            Expr::Or(a, b) => {
                let left = Self::evaluate_inner(region, occupied, active, a, column, unavailable);
                let right = Self::evaluate_inner(
                    region,
                    occupied,
                    active.intersect(left.inverted()),
                    b,
                    column,
                    unavailable,
                );
                left.union(right)
            }
            Expr::Not(inner) => active.intersect(
                Self::evaluate_inner(region, occupied, active, inner, column, unavailable)
                    .inverted(),
            ),
            _ => unreachable!("only validated predicates use the index"),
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
        fn sparse<T: Copy + Into<u64>>(
            entries: &[T],
            active: Mask,
            matches: impl Fn(i64) -> bool,
        ) -> Mask {
            let mut result = if matches(0) {
                Mask::FULL
            } else {
                Mask::default()
            };
            for &entry in entries {
                let bits = entry.into();
                let slot = bits as usize & ((1 << SLOT_BITS) - 1);
                result.set(slot, matches((bits >> SLOT_BITS) as i64));
            }
            active.intersect(result)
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
            Self::Absent => Mask::default(),
            Self::Partial(data) => {
                let (present, column) = data.as_ref();
                column.matching(*present, active.intersect(*present), matches)
            }
            Self::Constant(v) => {
                if matches(*v) {
                    active
                } else {
                    Mask::default()
                }
            }
            Self::Pair(values, bits) => {
                matching_flags(bits, active, |flag| matches(values[flag as usize]))
            }
            Self::X(x) => {
                // Every 32-bit row has the same horizontal pattern.
                let mut row = 0u64;
                for dx in 0..32 {
                    row |= u64::from(matches(x + dx)) << dx;
                }
                active.intersect(Mask([row | (row << 32); 16]))
            }
            Self::Z(z) => {
                // Each word represents two consecutive rows.
                let row = |dz| {
                    if matches(z + dz) {
                        u64::from(u32::MAX)
                    } else {
                        0
                    }
                };
                active.intersect(Mask(std::array::from_fn(|word| {
                    let dz = word as i64 * 2;
                    row(dz) | (row(dz + 1) << 32)
                })))
            }
            Self::Sparse16(row) => sparse(row, active, matches),
            Self::Sparse32(row) => sparse(row, active, matches),
            Self::Sparse64(row) => sparse(row, active, matches),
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
fn indexed_fields<'a>(expr: &'a Expr, fields: &mut Vec<&'a str>) -> Option<()> {
    let name = match expr {
        Expr::Test(Phase::Position, _) => return Some(()),
        Expr::Test(Phase::Header | Phase::Metadata | Phase::Counts, Test::Number(field, ..)) => {
            field.as_str()
        }
        Expr::Test(Phase::Metadata, Test::Stages(_)) => "status",
        Expr::Test(Phase::Compression, Test::Number(field, Op::Eq | Op::Ne, _)) => field.as_str(),
        Expr::And(a, b) | Expr::Or(a, b) => {
            indexed_fields(a, fields)?;
            return indexed_fields(b, fields);
        }
        Expr::Not(inner) => return indexed_fields(inner, fields),
        _ => return None,
    };
    if !fields.contains(&name) {
        fields.push(name);
    }
    Some(())
}

pub(super) struct Capture<'a> {
    fields: &'a [&'a str],
    expr: &'a Expr,
    index: &'a FilterIndex,
    owner: &'a Weak<World>,
    data: Mutex<Option<Vec<Data>>>,
    // Only a complete batch can establish this for the open world.
    aligned: AtomicBool,
}

// Region-local scratch space. Read all values from the same decoded record.
pub(super) struct Rows<'a>(Vec<(&'a str, Box<Row>, Mask)>);

impl Rows<'_> {
    pub(super) fn record(&mut self, slot: usize, record: &super::Record<'_>) {
        for (name, row, missing) in &mut self.0 {
            match record.number(name) {
                Some(n) => row[slot] = n,
                None => missing.set(slot, true),
            }
        }
    }
}

pub(super) fn aligned(
    region: Region,
    mask: Mask,
    active: Mask,
    expr: &Expr,
    mut cached: Decoded,
) -> Mask {
    let activity = Column::from_cache(&mut cached, "inhabitedtime", region, mask);
    let last_update = Column::from_cache(&mut cached, "lastupdate", region, mask);
    let light = Column::from_cache(&mut cached, "lightpopulated", region, mask);
    let status = Column::from_cache(&mut cached, "status", region, mask);
    let version = Column::from_cache(&mut cached, "dataversion", region, mask);
    let y = Column::from_cache(&mut cached, "ypos", region, mask);
    let (x, z) = region.chunk(0);
    let x = Column::X(i64::from(x));
    let z = Column::Z(i64::from(z));
    Column::evaluate(region, mask, active, expr, &|field| match field {
        "xpos" => &x,
        "zpos" => &z,
        "inhabitedtime" => activity.as_ref().expect("checked activity"),
        "lastupdate" => last_update.as_ref().expect("checked last update"),
        "lightpopulated" => light.as_ref().expect("checked light flag"),
        "status" => status.as_ref().expect("checked status"),
        "dataversion" => version.as_ref().expect("checked data version"),
        "ypos" => y.as_ref().expect("checked vertical position"),
        _ => unreachable!("only checked tile fields"),
    })
}

impl Capture<'_> {
    /// A header-only decision anywhere in the world invalidates this batch.
    /// Parallel scans can finish their private rows but cannot publish them.
    pub(super) fn discard(&self) {
        *self.data.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    pub(super) fn rows(
        &self,
        region: Region,
        occupied: Mask,
        pending: Mask,
        mut cached: Decoded,
    ) -> Rows<'_> {
        // When only exceptional slots need reading, seed the other entries
        // from verified tile data. record() always overwrites the exceptions.
        let mut rows = Vec::with_capacity(self.fields.len());
        for &name in self.fields {
            if let Some((values, missing)) = cached.take(name) {
                // Only seed verified slots. A newly read exception may have
                // a stored value even if its neighbours have none.
                rows.push((name, values, missing.intersect(pending.inverted())));
                continue;
            }
            let mut values = Box::new([0; 1024]);
            if pending != occupied {
                for slot in occupied.intersect(pending.inverted()).indices() {
                    let (x, z) = region.chunk(slot);
                    values[slot] = match name {
                        "xpos" => i64::from(x),
                        "zpos" => i64::from(z),
                        _ => unreachable!("only checked coordinate predicates"),
                    };
                }
            }
            rows.push((name, values, Mask::default()));
        }
        Rows(rows)
    }

    pub(super) fn add(&self, region: Region, mask: Mask, rows: Rows<'_>, aligned: bool) -> Mask {
        if !aligned {
            self.aligned.store(false, Ordering::Relaxed);
        }
        let packed = rows
            .0
            .into_iter()
            .map(|(name, row, missing)| {
                (name, Column::pack_present(name, region, mask, missing, row))
            })
            .collect::<Vec<_>>();
        self.add_packed(region, mask, packed)
    }

    pub(super) fn add_aligned(&self, region: Region, mask: Mask, mut cached: Decoded) -> Mask {
        let (x, z) = region.chunk(0);
        let packed = self
            .fields
            .iter()
            .map(|&name| {
                (
                    name,
                    match name {
                        "xpos" => Column::X(i64::from(x)),
                        "zpos" => Column::Z(i64::from(z)),
                        "inhabitedtime" | "lastupdate" | "status" | "dataversion" | "ypos"
                        | "lightpopulated" => Column::from_cache(&mut cached, name, region, mask)
                            .expect("checked column"),
                        _ => unreachable!("only checked tile fields"),
                    },
                )
            })
            .collect();
        self.add_packed(region, mask, packed)
    }

    fn add_packed(&self, region: Region, mask: Mask, packed: Vec<(&str, Column)>) -> Mask {
        let selected = Column::evaluate(region, mask, mask, self.expr, &|field| {
            &packed.iter().find(|(name, _)| *name == field).unwrap().1
        });
        let mut guard = self.data.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(columns) = guard.as_mut() {
            let mut bytes = 0;
            let mut grew = false;
            for (data, (_, column)) in columns.iter_mut().zip(packed) {
                let heap = column.heap_bytes();
                grew |= heap > 0;
                data.bytes += heap;
                bytes += data.bytes;
                if bytes > LIMIT {
                    // Keep returning query results but never publish a partial column.
                    *guard = None;
                    return selected;
                }
                data.rows.push((region, column));
            }
            if grew {
                self.index.reserve(self.owner, bytes);
            }
        }
        selected
    }
}

impl FilterIndex {
    /// Reuse verified region alignment across sessions for selection only.
    pub fn with_coordinate_cache() -> Self {
        Self {
            cache_root: super::coordinates::cache_root(),
            ..Self::default()
        }
    }

    fn columns(&self) -> std::sync::MutexGuard<'_, Columns> {
        self.saved.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn reserve(&self, world: &Weak<World>, bytes: usize) {
        let mut saved = self.columns();
        if saved.world.ptr_eq(world) {
            saved.reserve(bytes);
        }
    }
    pub fn clear(&self) {
        *self.columns() = Columns::default();
    }
    pub fn bytes(&self) -> usize {
        self.columns().bytes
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
        let mut fields = vec![];
        if indexed_fields(&query.expr, &mut fields).is_none() || fields.is_empty() {
            return query.run_inner(
                world,
                limit,
                query.standalone_filter(),
                Some(progress),
                None,
                self.cache_root.as_deref(),
            );
        }
        let check = || {
            ensure!(!progress.cancelled(), "Filter cancelled");
            Ok(())
        };
        check()?;
        let owner = Arc::downgrade(world);
        // An earlier full metadata pass can prove both stored axes for the
        // whole world, even if neither axis was requested at the time.
        let (inputs, implied_axes) = {
            let mut saved = self.columns();
            saved.for_world(&owner);
            let inputs = saved.acquire(&fields);
            if inputs.is_none() && saved.axes_verified && query.needs.stored_axes {
                let others = fields
                    .iter()
                    .copied()
                    .filter(|name| !matches!(*name, "xpos" | "zpos"))
                    .collect::<Vec<_>>();
                if others.is_empty() {
                    // Only the ordered list of nonempty regions is needed.
                    // Any complete snapshot for this world has that list.
                    // Borrow the newest one without changing eviction order.
                    (saved.entries.last().map(|s| vec![Arc::clone(s)]), true)
                } else {
                    (saved.acquire(&others), true)
                }
            } else {
                (inputs, false)
            }
        };
        if let Some(inputs) = inputs {
            progress
                .indexed
                .store(true, std::sync::atomic::Ordering::Relaxed);
            let hits = inputs[0]
                .data
                .rows
                .par_iter()
                .enumerate()
                .map(|(i, (region, first))| -> Result<_> {
                    check()?;
                    let occupied = world.regions[region];
                    let mut mask = occupied;
                    if let Some(only) = limit {
                        mask = mask.intersect(only.mask(*region));
                    }
                    // Every completed column covers the same nonempty
                    // regions in sorted order for this world instance.
                    let (x, z) = region.chunk(0);
                    let axes = (Column::X(x.into()), Column::Z(z.into()));
                    let lookup = |field: &str| {
                        if implied_axes {
                            match field {
                                "xpos" => return &axes.0,
                                "zpos" => return &axes.1,
                                _ => {}
                            }
                        }
                        if field == inputs[0].field {
                            return first;
                        }
                        let input = inputs[1..].iter().find(|s| s.field == field).unwrap();
                        let (other, column) = &input.data.rows[i];
                        debug_assert_eq!(region, other);
                        column
                    };
                    let selected = Column::evaluate(*region, occupied, mask, &query.expr, &lookup);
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
                    .map(|(r, m)| (r, m.into()))
                    .collect(),
            });
        }

        // Position tests can skip individual records or whole regions.
        // A miss must not publish the remaining values as a complete column.
        if query.needs.positions {
            return query.run_inner(
                world,
                limit,
                false,
                Some(progress),
                None,
                self.cache_root.as_deref(),
            );
        }
        // Populate several columns only when every value is already read
        // in the same phase. A timestamp or codec can short-circuit decoding,
        // and a metadata test can avoid reading a damaged entity sidecar.
        let needs = &query.needs;
        let mixed_phases = fields.len() > 1
            && (needs.timestamps || needs.method || (needs.fields && needs.counts));
        let bytes = world
            .regions
            .len()
            .saturating_mul(size_of::<(Region, Column)>());
        let total = bytes.saturating_mul(fields.len());
        if limit.is_some() || mixed_phases || total > LIMIT {
            return query.run_inner(
                world,
                limit,
                false,
                Some(progress),
                None,
                self.cache_root.as_deref(),
            );
        }
        self.reserve(&owner, total);
        let capture = Capture {
            aligned: AtomicBool::new(true),
            fields: &fields,
            expr: &query.expr,
            index: self,
            owner: &owner,
            data: Mutex::new(Some(
                fields
                    .iter()
                    .map(|_| Data {
                        rows: Vec::with_capacity(world.regions.len()),
                        bytes,
                    })
                    .collect(),
            )),
        };
        let result = query.run_inner(
            world,
            None,
            false,
            Some(progress),
            Some(&capture),
            self.cache_root.as_deref(),
        )?;
        world.check_revision_while(check)?;
        check()?;
        if let Some(mut columns) = capture.data.into_inner().unwrap_or_else(|e| e.into_inner()) {
            for data in &mut columns {
                data.rows.sort_unstable_by_key(|(region, _)| *region);
            }
            let mut saved = self.columns();
            if saved.world.ptr_eq(&owner) && capture.aligned.into_inner() {
                saved.axes_verified = true;
            }
            for (field, data) in fields.into_iter().zip(columns) {
                saved.publish(&owner, field, data);
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
#[path = "query_pair_tests.rs"]
mod pair_tests;

#[cfg(test)]
#[path = "query_index_bench.rs"]
mod bench;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a generated --side 64 fixture at MCA_SELECTOR_SCALE_FIXTURE"]
    fn time_axes_after_activity() -> Result<()> {
        use crate::selection::Combine;
        let root = std::env::var_os("MCA_SELECTOR_SCALE_FIXTURE").unwrap();
        let world = Arc::new(World::open(std::path::Path::new(&root))?);
        assert_eq!(world.count, 4_194_304);
        let activity = Query::parse("InhabitedTime < 1200")?;
        let axes = Query::parse("xPos < -128")?;
        let scratch = tempfile::tempdir()?;
        for cache_root in [Some(scratch.path().to_owned()), None] {
            let disk = cache_root.is_some();
            let index = FilterIndex {
                cache_root,
                ..Default::default()
            };
            let initial = index.select(&activity, &world, None, &Progress::default())?;
            assert_eq!(world.count_selected(&initial), 419_428);
            let bytes = index.bytes();
            let visible = (-3..3).flat_map(|x| (-2..2).map(move |z| Region(x, z)));
            let progress = Progress::with_radius_preview(Combine::Replace, visible, 128);
            let start = std::time::Instant::now();
            let found = index.select(&axes, &world, None, &progress)?;
            let scan = start.elapsed();
            let grown = found.expand_into_while(128, Some(&world.regions), || true)?;
            let total = start.elapsed();
            eprintln!(
                "disk={disk} scan={scan:?} total={total:?} bytes={}",
                index.bytes()
            );
            assert!(progress.used_index());
            assert_eq!(progress.verified_regions(), 0);
            assert_eq!(progress.completed(), world.regions.len());
            assert_eq!(index.bytes(), bytes);
            // Every region is full. Both cutoffs are exact region boundaries.
            for (&r, &occupied) in &world.regions {
                assert_eq!(
                    found.mask(r),
                    if r.0 < -4 { occupied } else { Mask::default() }
                );
                assert_eq!(
                    grown.mask(r),
                    if r.0 < 0 { occupied } else { Mask::default() }
                );
            }
            assert_eq!(world.count_selected(&grown), 2_097_152);
        }
        Ok(())
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn disk_checks_feed_complete_desktop_columns_and_recheck_open_files() -> Result<()> {
        use crate::{
            fixture,
            region::{Writer, encode},
        };
        use fastnbt::nbt;

        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("generated");
        fixture::generate(&path, 2, false)?;
        let root = scratch.path();
        let new_index = || FilterIndex {
            cache_root: Some(root.to_owned()),
            ..Default::default()
        };
        let first = Arc::new(World::open(&path)?);
        let coords = Query::parse("xPos >= -10 AND zPos < 12")?;
        let stop = Progress::default();
        stop.cancel();
        assert!(new_index().select(&coords, &first, None, &stop).is_err());
        assert!(!root.join("MCA Selector/tiles.sqlite").exists());

        // A different query in one session can validate the next session's layout.
        let activity = Query::parse("InhabitedTime < 1200")?;
        let active = new_index();
        active.select(&activity, &first, None, &Progress::default())?;
        let bytes = active.bytes();
        let mixed = Query::parse("xPos = -1 AND (InhabitedTime < 1200 OR zPos = 0)")?;
        let progress = Progress::default();
        assert_eq!(
            active.select(&mixed, &first, None, &progress)?,
            mixed.run(&first, None)?
        );
        assert!(progress.used_index());
        assert_eq!(progress.verified_regions(), 0);
        assert_eq!(active.bytes(), bytes);
        let opened = Arc::new(World::open(&path)?);
        let updates = new_index();
        for (query, reused) in [
            ("LastUpdate > 1234600 AND xPos < 5", 4),
            ("LastUpdate = 1234567 OR xPos != -7", 0),
        ] {
            let query = Query::parse(query)?;
            let progress = Progress::default();
            assert_eq!(
                updates.select(&query, &opened, None, &progress)?,
                query.run(&opened, None)?
            );
            assert_eq!(progress.verified_regions(), reused);
            assert_eq!(progress.used_index(), reused == 0);
        }
        let cache = new_index();
        let progress = Progress::default();
        let found = cache.select(&coords, &opened, None, &progress)?;
        assert_eq!(progress.verified_regions(), 4);
        assert_eq!(found, coords.run(&opened, None)?);
        let other = Query::parse("zPos > 11 OR xPos = -1")?;
        let progress = Progress::default();
        assert_eq!(
            cache.select(&other, &opened, None, &progress)?,
            other.run(&opened, None)?
        );
        assert!(progress.used_index());
        assert_eq!(progress.verified_regions(), 0);

        // After replacing a region, a still-open world must reject even a
        // disk hit. On reopen, keep the three valid regions and record the
        // exception as real stored values in the in-memory columns.
        let dir = path.join("region");
        let r = Region(0, 0);
        let mut writer = Writer::create(&root.join("replacement.mca"))?;
        let data = nbt!({"DataVersion":3465,"xPos":-1234,"zPos":9});
        writer.push(0, 0, &encode(&fastnbt::to_bytes(&data)?)?)?;
        // Keep a verified neighbor. The on-disk exception map may prune
        // CSV reads but must never turn the whole desktop column into X/Z.
        writer.push(1, 0, &fixture::chunk(1, 0, false)?)?;
        writer.finish()?;
        std::fs::copy(root.join("replacement.mca"), dir.join(r.name()))?;
        let progress = Progress::default();
        assert!(
            new_index()
                .select(&coords, &opened, None, &progress)
                .is_err()
        );
        let changed = Arc::new(World::open(&path)?);
        // Reusing a FilterIndex across a reload must drop the implied axes.
        // A single misplaced record prevents the new activity batch from
        // reinstating them, even though three regions remain valid on disk.
        active.select(&activity, &changed, None, &Progress::default())?;
        let exception = Query::parse("xPos = -1234 AND InhabitedTime < 1200")?;
        let progress = Progress::default();
        let result = active.select(&exception, &changed, None, &progress)?;
        assert!(!progress.used_index() && result.contains(0, 0));
        assert_eq!(result, exception.run(&changed, None)?);
        let progress = Progress::default();
        let cache = new_index();
        assert_eq!(
            cache.select(&coords, &changed, None, &progress)?,
            coords.run(&changed, None)?
        );
        assert_eq!(progress.verified_regions(), 4);
        let wrong_slot = Query::parse("xPos = -1234 AND zPos = 9")?;
        let progress = Progress::default();
        let expected = cache.select(&wrong_slot, &changed, None, &progress)?;
        assert!(progress.used_index() && expected.contains(0, 0));
        assert_eq!(expected, wrong_slot.run(&changed, None)?);
        let neighbor = Query::parse("xPos = 1 AND zPos = 0")?;
        let progress = Progress::default();
        let found = cache.select(&neighbor, &changed, None, &progress)?;
        assert!(progress.used_index() && found.contains(1, 0) && !found.contains(0, 0));
        assert_eq!(found, neighbor.run(&changed, None)?);
        Ok(())
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn rendered_activity_and_scanned_exceptions_form_complete_desktop_columns() -> Result<()> {
        use crate::{
            fixture,
            region::{Writer, encode},
            tiles::{Display, Tiles},
        };
        use fastnbt::nbt;

        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("generated");
        fixture::generate(&path, 2, false)?;
        let folder = scratch.path().join("MCA Selector");
        std::fs::create_dir(&folder)?;
        // Three aligned dense regions and one sparse region with a
        // misplaced entry. Its saved X and activity must both win.
        let mut writer = Writer::create(&scratch.path().join("sparse.mca"))?;
        let moved = nbt!({"DataVersion":3465,"xPos":-777,"zPos":-2,"InhabitedTime":70000i64,"isLightOn":1i8});
        writer.push(0, 0, &encode(&fastnbt::to_bytes(&moved)?)?)?;
        writer.push(1, 0, &fixture::chunk(1, 0, false)?)?;
        writer.push(1023, 0, &fixture::chunk(31, 31, false)?)?;
        writer.finish()?;
        std::fs::copy(
            scratch.path().join("sparse.mca"),
            path.join("region/r.0.0.mca"),
        )?;
        let world = Arc::new(World::open(&path)?);
        let tiles = Tiles::open(&path, &folder.join("tiles.sqlite"), Display::default())?;
        for &pos in world.regions.keys() {
            tiles.preview_at(pos, None, 16)?;
        }
        let new_index = || FilterIndex {
            cache_root: Some(scratch.path().to_owned()),
            ..Default::default()
        };
        let check = |index: &FilterIndex, expr, reused, indexed| -> Result<Selection> {
            let query = Query::parse(expr)?;
            let progress = Progress::default();
            let found = index.select(&query, &world, None, &progress)?;
            assert_eq!(found, query.run(&world, None)?, "{expr}");
            assert_eq!(progress.verified_regions(), reused, "{expr}");
            assert_eq!(progress.used_index(), indexed, "{expr}");
            Ok(found)
        };
        // A fresh desktop preview can join the live timestamps with the
        // rendered fields, leaving the misplaced slot for the reader.
        let preview = new_index();
        let query = Query::parse(
            "Timestamp >= 0 AND (xPos = -777 OR (yPos = -4 AND InhabitedTime < 1200))",
        )?;
        let progress = Progress::with_radius_preview(
            crate::selection::Combine::Replace,
            [Region(0, 0), Region(-1, -1)],
            0,
        );
        let hits = preview.select(&query, &world, None, &progress)?;
        assert_eq!(hits, query.run(&world, None)?);
        assert!(hits.contains(0, 0) && hits.contains(1, 0));
        assert_eq!(progress.verified_regions(), 4);
        assert_eq!(progress.completed(), 4);
        assert_eq!(preview.bytes(), 0);
        let heights = new_index();
        let below = check(&heights, "yPos = -4", 4, false)?;
        assert!(below.contains(1, 0) && !below.contains(0, 0));
        assert!(!check(&heights, "yPos != -4", 0, true)?.contains(0, 0));
        assert!(check(&heights, "!(yPos = -4)", 0, true)?.contains(0, 0));
        let lights = new_index();
        assert!(check(&lights, "LightPopulated = 1", 4, false)?.contains(0, 0));
        assert!(!check(&lights, "LightPopulated = 0", 0, true)?.contains(0, 0));
        // A single misplaced slot rules out inferring the stored axes.
        assert!(check(&lights, "xPos = -777 AND zPos = -2", 4, false)?.contains(0, 0));
        let first = new_index();
        check(&first, "InhabitedTime < 1200", 4, false)?;
        let active = check(&first, "InhabitedTime > 60000", 0, true)?;
        assert!(active.contains(0, 0) && !active.contains(1, 0));
        // The mixed world cannot infer all stored axes from a time column.
        let expr = "xPos = -777 AND zPos = -2 AND InhabitedTime > 60000";
        assert_eq!(check(&first, expr, 4, false)?, active);
        let second = new_index();
        assert_eq!(check(&second, expr, 4, false)?, active);
        check(
            &second,
            "InhabitedTime < 1000 AND (xPos > 0 OR zPos < -8)",
            0,
            true,
        )?;
        check(&second, "xPos = 0 AND zPos = 0", 0, true)?;
        let third = new_index();
        check(&third, "InhabitedTime < 1200 AND Status = full", 4, false)?;
        check(&third, "Status != empty OR InhabitedTime >= 6000", 0, true)?;
        let versions = new_index();
        let located = check(&versions, "DataVersion = 3465 AND xPos = -777", 4, false)?;
        assert_eq!(located, active);
        check(&versions, "DataVersion != 3465 OR xPos = 1", 0, true)?;
        Ok(())
    }

    #[test]
    #[cfg(any(windows, unix))]
    fn desktop_versions_retain_missing_slots_beside_misplaced_chunks() -> Result<()> {
        use crate::region::{Writer, encode};
        use fastnbt::nbt;

        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("generated");
        let dir = path.join("region");
        std::fs::create_dir_all(&dir)?;
        // One fully aligned region, one with a saved version in a misplaced
        // slot, and one pre-version region. All three have missing tags.
        for r in 0..3 {
            let mut writer = Writer::create(&dir.join(Region(r, 0).name()))?;
            let x = 32 * r;
            let old = nbt!({"Level":{"xPos":x,"zPos":0}});
            writer.push(0, 0, &encode(&fastnbt::to_bytes(&old)?)?)?;
            if r != 2 {
                let stored = if r == 0 { 1 } else { -777 };
                let versioned = nbt!({"DataVersion":100,"Level":{"xPos":stored,"zPos":0}});
                writer.push(1, 0, &encode(&fastnbt::to_bytes(&versioned)?)?)?;
            }
            if r == 1 {
                // Version zero compares as zero, but has no recognized
                // coordinate layout. It must be read as an exception.
                let zero = nbt!({"DataVersion":0,"Level":{"xPos":34,"zPos":0}});
                writer.push(2, 0, &encode(&fastnbt::to_bytes(&zero)?)?)?;
            }
            writer.finish()?;
        }
        let world = Arc::new(World::open(&path)?);
        let open = || FilterIndex {
            cache_root: Some(scratch.path().to_owned()),
            ..Default::default()
        };
        let select = |index: &FilterIndex, text, reused, indexed| -> Result<Selection> {
            let query = Query::parse(text)?;
            let progress = Progress::default();
            let result = index.select(&query, &world, None, &progress)?;
            assert_eq!(result, query.run(&world, None)?, "{text}");
            assert_eq!(progress.verified_regions(), reused, "{text}");
            assert_eq!(progress.used_index(), indexed, "{text}");
            Ok(result)
        };
        select(&open(), "xPos >= 0", 0, false)?;
        let index = open();
        let hits = select(&index, "DataVersion = 100 AND xPos < 2", 3, false)?;
        assert!(hits.contains(1, 0) && hits.contains(33, 0));
        assert!(!hits.contains(0, 0) && !hits.contains(32, 0) && !hits.contains(64, 0));
        select(&index, "DataVersion != 7 AND xPos = -777", 0, true)?;
        let zero = select(&index, "DataVersion = 0", 0, true)?;
        assert!(zero.contains(34, 0) && !zero.contains(32, 0));
        select(&index, "DataVersion = 0 AND xPos < 50", 0, true)?;
        let absent = select(&index, "!(DataVersion >= 0)", 0, true)?;
        assert!(absent.contains(0, 0) && absent.contains(32, 0) && absent.contains(64, 0));
        assert!(!absent.contains(1, 0) && !absent.contains(33, 0));
        Ok(())
    }

    #[test]
    fn status_scan_seeds_activity_for_a_reopened_desktop_world() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("world");
        crate::fixture::generate(&path, 2, false)?;
        let new_index = || FilterIndex {
            cache_root: Some(temp.path().to_owned()),
            ..Default::default()
        };
        let status = Query::parse("Status = full")?;
        new_index().select(
            &status,
            &Arc::new(World::open(&path)?),
            None,
            &Progress::default(),
        )?;
        let reopened = Arc::new(World::open(&path)?);
        let activity = Query::parse("InhabitedTime < 1200")?;
        let progress = Progress::default();
        let actual = new_index().select(&activity, &reopened, None, &progress)?;
        assert_eq!(actual, activity.run(&reopened, None)?);
        assert_eq!(progress.verified_regions(), 4);
        Ok(())
    }

    #[test]
    fn pruned_desktop_queries_do_not_publish_incomplete_columns() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("world");
        crate::fixture::generate(&path, 2, false)?;
        let world = Arc::new(World::open(&path)?);
        let index = FilterIndex {
            cache_root: Some(temp.path().to_owned()),
            ..Default::default()
        };
        let check = |expr, verified, indexed| -> Result<()> {
            let query = Query::parse(expr)?;
            let progress = Progress::default();
            assert_eq!(
                index.select(&query, &world, None, &progress)?,
                query.run(&world, None)?,
                "{expr}"
            );
            assert_eq!(progress.verified_regions(), verified, "{expr}");
            assert_eq!(progress.used_index(), indexed, "{expr}");
            Ok(())
        };
        check("xPos >= -32 AND zPos < 32", 0, false)?;
        // Simulate an older layout record without any metadata columns.
        rusqlite::Connection::open(temp.path().join("MCA Selector/tiles.sqlite"))?
            .execute_batch("UPDATE coordinate_checks SET activity=NULL, status=NULL")?;
        let before = index.bytes();
        check("xPos = -1 AND InhabitedTime < 1200", 4, false)?;
        check("zPos < 0 OR Status = full", 2, false)?;
        assert_eq!(index.bytes(), before);
        check("InhabitedTime >= 0", 0, false)?;
        // Only the two regions not decided by zPos had a complete
        // status scan. The others still need reading before indexing.
        check("Status != empty", 2, false)?;
        check(
            "zPos > -5 AND (InhabitedTime > 200 OR Status = empty)",
            0,
            true,
        )?;
        Ok(())
    }

    #[test]
    fn coordinate_columns_only_encode_verified_slots() {
        let region = Region(-12, 31);
        let sparse = Mask([0x8000_0001_aaa1_00c0; 16]);
        for (field, axis) in [("xpos", 0), ("zpos", 1)] {
            let coord = |i| {
                let (x, z) = region.chunk(i);
                i64::from([x, z][axis])
            };
            for occupied in [Mask::FULL, sparse] {
                let mut row = Box::new(std::array::from_fn(coord));
                let absent = occupied.indices().nth(4).unwrap();
                let mut missing = Mask::default();
                missing.set(absent, true);
                let dense =
                    Column::pack_present(field, region, occupied, Mask::default(), row.clone());
                assert_eq!(dense.heap_bytes(), 0);
                assert!(matches!(dense, Column::X(_) | Column::Z(_)));
                row[absent] = i64::from(i32::MAX);
                let nullable = Column::pack_present(field, region, occupied, missing, row.clone());
                let unusual =
                    Column::pack_present(field, region, occupied, Mask::default(), row.clone());
                assert!(unusual.heap_bytes() > 0);
                for op in [Op::Eq, Op::Ne, Op::Lt, Op::Le, Op::Gt, Op::Ge] {
                    for t in [
                        i64::MIN,
                        coord(0),
                        coord(546),
                        coord(1023),
                        i64::from(i32::MAX),
                        i64::MAX,
                    ] {
                        for active in [occupied, occupied.intersect(Mask([0xdead_beef; 16]))] {
                            let mut expected = Mask::default();
                            for i in active.indices() {
                                expected.set(i, op.compare(coord(i), t));
                            }
                            assert_eq!(dense.select(occupied, active, op, t), expected);
                            expected.set(absent, false);
                            assert_eq!(nullable.select(occupied, active, op, t), expected);
                            expected.set(
                                absent,
                                active.contains(absent) && op.compare(row[absent], t),
                            );
                            assert_eq!(unusual.select(occupied, active, op, t), expected);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn every_stage_distinguishes_bare_and_namespaced_spellings() {
        let mut stored = vec!["mod:full".to_string()];
        for stage in STATUS_NAMES {
            stored.extend([stage.to_string(), format!("minecraft:{stage}")]);
        }
        for (i, name) in stored.iter().enumerate() {
            assert_eq!(status_code(name).unwrap_or(0), i as u8);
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
    fn packed_light_queries_use_absolute_slots_and_respect_active_masks() {
        let alternating = Mask([0x5555_aaaa_5555_aaaa; 16]);
        for occupied in [Mask::FULL, Mask([0x1234_5678_90ab_cdef; 16])] {
            let ones = alternating.intersect(occupied);
            let mut cached = Decoded {
                light: Some(Box::new(ones)),
                ..Default::default()
            };
            let values = Box::new(std::array::from_fn(|i| i64::from(ones.contains(i))));
            for col in [
                Column::pack(occupied, values),
                Column::from_cache(&mut cached, "lightpopulated", Region(-1, 0), occupied).unwrap(),
            ] {
                assert_eq!(col.heap_bytes(), size_of::<Mask>());
                for active in [occupied, occupied.intersect(Mask([0x7111_3008; 16]))] {
                    assert_eq!(
                        col.matching(occupied, active, |v| v == 1),
                        active.intersect(ones)
                    );
                    assert_eq!(
                        col.matching(occupied, active, |v| v == 0),
                        active.intersect(ones.inverted())
                    );
                    assert_eq!(col.matching(occupied, active, |v| v <= 1), active);
                    assert!(col.matching(occupied, active, |v| v > 1).is_empty());
                }
            }
        }
    }

    #[test]
    fn cached_stages_reuse_dense_bytes_and_respect_holes_and_zero_codes() {
        let dense = Box::new(std::array::from_fn(|i| (i % 5) as u8));
        let original = dense.as_ptr();
        let mut cached = Decoded {
            status: Some(dense),
            ..Default::default()
        };
        let full = Column::from_cache(&mut cached, "status", Region(1, -1), Mask::FULL).unwrap();
        assert!(cached.status.is_none());
        assert!(matches!(&full, Column::Bytes(0, row) if row.as_ptr() == original));
        let mut sparse = [0; 1024];
        sparse[1023] = 2;
        for (values, occupied, expected_bytes) in [
            ([2; 1024], Mask::FULL, 0),
            ([0; 1024], Mask::FULL, 0),
            (sparse, Mask::FULL, 2),
            (
                std::array::from_fn(|i| (i % 5) as u8),
                Mask([0x8821; 16]),
                64,
            ),
        ] {
            cached.status = Some(Box::new(values));
            let column =
                Column::from_cache(&mut cached, "status", Region(1, -1), occupied).unwrap();
            assert!(cached.status.is_none());
            assert_eq!(column.heap_bytes(), expected_bytes);
            for active in [occupied, occupied.intersect(Mask([0x8020; 16]))] {
                for code in 0..5 {
                    let mut expected = Mask::default();
                    for slot in active.indices() {
                        expected.set(slot, values[slot] == code);
                    }
                    assert_eq!(
                        column.matching(occupied, active, |v| v == i64::from(code)),
                        expected
                    );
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

    #[test]
    fn sparse_values_keep_their_slots_and_distinguish_missing_fields() {
        let mut missing = Mask::default();
        missing.set(1, true);
        for (occupied, missing) in [
            (Mask::FULL, Mask::default()),
            (Mask::FULL, missing),
            (Mask([0x8000_0400_0000_0003; 16]), missing),
        ] {
            for (high, width) in [
                (1, 2),
                (63, 2),
                (64, 4),
                (255, 4),
                (256, 4),
                ((1 << 22) - 1, 4),
                (1 << 22, 8),
                ((1 << 54) - 1, 8),
            ] {
                let mut values = Box::new([0; 1024]);
                values[0] = 1;
                if missing.contains(1) {
                    values[1] = i64::MIN;
                }
                values[63] = high;
                values[64] = 1;
                values[1023] = high;
                let column = Column::pack_present(
                    "dataversion",
                    Region(0, 0),
                    occupied,
                    missing,
                    values.clone(),
                );
                let overhead = if missing.is_empty() {
                    0
                } else {
                    size_of::<(Mask, Column)>()
                };
                assert_eq!(column.heap_bytes(), overhead + width * 4);
                let scope = occupied.intersect(Mask([0x8000_0000_0000_0002; 16]));
                for active in [occupied, scope, occupied.intersect(scope.inverted())] {
                    for op in [Op::Eq, Op::Ne, Op::Gt, Op::Ge, Op::Lt, Op::Le] {
                        for t in [-1, 0, 1, high - 1, high, high + 1] {
                            let mut expected = Mask::default();
                            for slot in active.indices() {
                                expected.set(
                                    slot,
                                    !missing.contains(slot) && op.compare(values[slot], t),
                                );
                            }
                            assert_eq!(column.select(occupied, active, op, t), expected);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn sparse_encoding_falls_back_before_overflow_or_a_size_tie() {
        for high in [1 << 54, i64::MAX, -1, i64::MIN] {
            let mut values = Box::new([0; 1024]);
            values[1023] = high;
            let column = Column::pack(Mask::FULL, values);
            let hits = column.select(Mask::FULL, Mask::FULL, Op::Eq, high);
            assert_eq!(hits.len(), 1);
            assert!(hits.contains(1023));
        }
        for (mask, count) in [(Mask::FULL, 129), (Mask([u32::MAX as u64; 16]), 128)] {
            let mut values = Box::new([0; 1024]);
            for i in mask.indices().take(count) {
                values[i] = 255;
            }
            // Keep three distinct values so this exercises the sparse
            // threshold independently of two-value compression.
            values[1] = 254;
            assert!(matches!(
                Column::pack(mask, values.clone()),
                Column::Bytes(..)
            ));
            values[0] = 0;
            assert_eq!(Column::pack(mask, values).heap_bytes(), (count - 1) * 4);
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
    fn active_columns_share_one_budget_and_evict_the_least_recently_used() {
        let mut saved = Columns::default();
        let owner = Weak::new();
        let data = |bytes| Data {
            rows: vec![],
            bytes,
        };
        saved.publish(&owner, "status", data(200));
        saved.publish(&owner, "timestamp", data(800));
        saved.publish(&owner, "border", data(100));
        // Reuse status and border. A partial miss must not promote timestamp.
        assert!(saved.acquire(&["border", "status"]).is_some());
        assert!(saved.acquire(&["timestamp", "missing"]).is_none());
        saved.publish(&owner, "inhabitedtime", data(LIMIT - 300));
        assert_eq!(saved.bytes, LIMIT);
        assert!(saved.acquire(&["timestamp"]).is_none());
        assert!(
            saved
                .acquire(&["status", "border", "inhabitedtime"])
                .is_some()
        );
        saved.publish(&owner, "status", data(LIMIT));
        assert_eq!(saved.entries.len(), 3);
        saved.reserve(LIMIT);
        assert_eq!(saved.bytes, 0);
        assert!(saved.entries.is_empty());
    }

    #[test]
    fn budget_overflow_discards_all_rows() {
        let capture = Capture {
            aligned: AtomicBool::new(true),
            index: &FilterIndex::default(),
            owner: &Weak::new(),
            fields: &["lastupdate"],
            expr: &Expr::Test(
                Phase::Metadata,
                Test::Number("lastupdate".into(), Op::Lt, 5),
            ),
            data: Mutex::new(Some(vec![Data {
                rows: Vec::new(),
                bytes: LIMIT - 1,
            }])),
        };
        let mut row = Box::new([0; 1024]);
        row[0] = 9;
        let hits = capture.add(
            Region(0, 0),
            Mask::FULL,
            Rows(vec![("lastupdate", row, Mask::default())]),
            false,
        );
        assert_eq!(hits.len(), 1023);
        assert!(!hits.contains(0));
        assert!(capture.data.into_inner().unwrap().is_none());
    }
}
