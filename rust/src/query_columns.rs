//! Bounded, independently recoverable metadata columns for verified terrain.
//! A search holds compressed rows and expands only those in use by a worker.
use super::{
    Fields, Needs,
    index::{self, Row},
    syntax::STATUS_NAMES,
};
use crate::selection::{Mask, Region};
use lz4_flex::block::{compress, decompress_into};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::LazyLock};

const MAX_BLOB: usize = 4096;
const BUDGET: usize = 16 * 1024 * 1024;
const SLOTS: usize = 1024;

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) enum Kind {
    Activity,
    LastUpdate,
    Light,
    Status,
    DataVersion,
    YPosition,
}
use Kind::*;

impl Kind {
    const ALL: [Self; 6] = [Activity, LastUpdate, Status, DataVersion, Light, YPosition];

    fn checksum(self, token: &[u8], payload: &[u8]) -> [u8; 32] {
        // Codes depend on the order of the built-in stages. A changed
        // catalog must not reinterpret saved codes from an earlier build.
        static STATUS: LazyLock<Sha256> = LazyLock::new(|| {
            Sha256::new()
                .chain_update(b"status-v1\0")
                .chain_update(STATUS_NAMES.join("\0"))
        });
        let prefix = match self {
            // Older rows did not verify the overlay field layout.
            Activity => Sha256::new().chain_update(b"inhabited-time-overlay-v3"),
            LastUpdate => Sha256::new().chain_update(b"last-update-overlay-deltas-v2"),
            Light => Sha256::new().chain_update(b"light-populated-v1"),
            Status => STATUS.clone(),
            DataVersion => Sha256::new().chain_update(b"data-version-i32-v1"),
            YPosition => Sha256::new().chain_update(b"y-position-i32-v1"),
        };
        prefix
            .chain_update(token)
            .chain_update(payload)
            .finalize()
            .into()
    }

    fn bind(self, token: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut blob = Vec::with_capacity(32 + payload.len());
        blob.extend_from_slice(&self.checksum(token, payload));
        blob.extend_from_slice(payload);
        blob
    }
}

pub(super) struct Columns<T, S = T, V = T, L = T> {
    pub(super) activity: Option<T>,
    pub(super) last_update: Option<T>,
    pub(super) status: Option<S>,
    pub(super) data_version: Option<V>,
    pub(super) y_pos: Option<V>,
    pub(super) light: Option<L>,
}

impl<T, S, V, L> Default for Columns<T, S, V, L> {
    fn default() -> Self {
        Self {
            activity: None,
            last_update: None,
            status: None,
            data_version: None,
            y_pos: None,
            light: None,
        }
    }
}

impl<T, S, V, L> Columns<T, S, V, L> {
    pub(super) fn is_empty(&self) -> bool {
        self.activity.is_none()
            && self.last_update.is_none()
            && self.status.is_none()
            && self.data_version.is_none()
            && self.y_pos.is_none()
            && self.light.is_none()
    }
}

const INT_BYTES: usize = SLOTS * 4;
const OPTIONAL_BYTES: usize = INT_BYTES + SLOTS / 8;

// Collect and decompress directly in the on-disk representation. The
// general i64 index only needs a wider copy if it takes this column.
pub(super) struct OptionalInts(Box<[u8; OPTIONAL_BYTES]>);

impl OptionalInts {
    pub(super) fn new() -> Self {
        Self(Box::new([0; OPTIONAL_BYTES]))
    }

    // The scan visits each verified slot once. Missing has its own bit
    // because every signed integer, including zero, is a legal value.
    pub(super) fn record(&mut self, i: usize, value: Option<i32>) {
        if let Some(v) = value {
            self.0.as_chunks_mut::<4>().0[i] = v.to_le_bytes();
        } else {
            self.0[INT_BYTES + i / 8] |= 1 << (i % 8);
        }
    }

    fn value(&self, i: usize) -> i64 {
        i32::from_le_bytes(self.0.as_chunks::<4>().0[i]).into()
    }

    pub(super) fn get(&self, i: usize) -> Option<i64> {
        (self.0[INT_BYTES + i / 8] & (1 << (i % 8)) == 0).then(|| self.value(i))
    }

    fn missing(&self) -> Mask {
        let words = self.0[INT_BYTES..].as_chunks::<8>().0;
        Mask(std::array::from_fn(|i| u64::from_le_bytes(words[i])))
    }

    fn expand(&self) -> (Box<Row>, Mask) {
        (
            Box::new(std::array::from_fn(|i| self.value(i))),
            self.missing(),
        )
    }
}

pub(super) type Decoded = Columns<Box<Row>, Box<[u8; SLOTS]>, OptionalInts, Box<Mask>>;
pub(super) type Packed = Columns<Box<[u8]>>;

impl Decoded {
    pub(super) fn all() -> Self {
        Self::new(|_| true)
    }

    fn new(wanted: impl Fn(Kind) -> bool) -> Self {
        Self {
            activity: wanted(Activity).then(|| Box::new([0; SLOTS])),
            last_update: wanted(LastUpdate).then(|| Box::new([0; SLOTS])),
            status: wanted(Status).then(|| Box::new([0; SLOTS])),
            data_version: wanted(DataVersion).then(OptionalInts::new),
            y_pos: wanted(YPosition).then(OptionalInts::new),
            light: wanted(Light).then(Box::default),
        }
    }

    pub(super) fn take(&mut self, name: &str) -> Option<(Box<Row>, Mask)> {
        let row = match name {
            "inhabitedtime" => self.activity.take()?,
            "lastupdate" => self.last_update.take()?,
            "lightpopulated" => {
                let ones = self.light.take()?;
                Box::new(std::array::from_fn(|i| i64::from(ones.contains(i))))
            }
            "status" => {
                let codes = self.status.take()?;
                Box::new(std::array::from_fn(|i| i64::from(codes[i])))
            }
            "dataversion" => return Some(self.data_version.take()?.expand()),
            "ypos" => return Some(self.y_pos.take()?.expand()),
            _ => return None,
        };
        Some((row, Mask::default()))
    }

    pub(super) fn complete(&self, needs: &Needs) -> bool {
        (!needs.activity || self.activity.is_some())
            && (!needs.last_update || self.last_update.is_some())
            && (!needs.light || self.light.is_some())
            && (!needs.status || self.status.is_some())
            && (!needs.data_version || self.data_version.is_some())
            && (!needs.y_pos || self.y_pos.is_some())
    }

    pub(super) fn record(&mut self, i: usize, fields: &Fields) {
        // Positional NBT may have different meanings in a filter and a sum.
        // Never let either time column hide that difference on a later read.
        if fields.overlay_version().is_some() {
            if let Some(row) = &mut self.activity {
                row[i] = fields.inhabited_time();
            }
            if let Some(row) = &mut self.last_update {
                row[i] = fields.Level.as_deref().unwrap_or(fields).LastUpdate;
            }
        } else {
            self.activity = None;
            self.last_update = None;
        }
        // Missing and mistyped tags never match a comparison (including !=).
        // Never substitute a default or a layout hint for a stored TAG_Int.
        if let Some(row) = &mut self.data_version {
            row.record(i, fields.data_version());
        }
        if let Some(row) = &mut self.y_pos {
            row.record(i, fields.coordinate("ypos"));
        }
        if let Some(row) = &mut self.status {
            row[i] = fields.status().and_then(index::status_code).unwrap_or(0);
        }
        if let Some(ones) = &mut self.light {
            // A modded byte can compare unequal to both 0 and 1. Keep
            // scanning this column rather than rounding it to a boolean.
            match fields.light() {
                0 => (),
                1 => ones.set(i, true),
                _ => self.light = None,
            }
        }
    }

    pub(super) fn pack(self) -> Packed {
        Columns {
            activity: self.activity.as_deref().and_then(pack_ticks),
            last_update: self.last_update.as_deref().and_then(pack_updates),
            light: self.light.as_deref().map(pack_light),
            data_version: self.data_version.as_ref().and_then(pack_optional_ints),
            y_pos: self.y_pos.as_ref().and_then(pack_optional_ints),
            status: self
                .status
                .map(|row| compress(row.as_ref()).into_boxed_slice()),
        }
    }
}

impl Packed {
    pub(super) fn bind(&self, token: &[u8]) -> Columns<Vec<u8>> {
        Columns {
            activity: self
                .activity
                .as_deref()
                .map(|payload| Activity.bind(token, payload)),
            last_update: self
                .last_update
                .as_deref()
                .map(|payload| LastUpdate.bind(token, payload)),
            light: self
                .light
                .as_deref()
                .map(|payload| Light.bind(token, payload)),
            status: self
                .status
                .as_deref()
                .map(|payload| Status.bind(token, payload)),
            data_version: self
                .data_version
                .as_deref()
                .map(|payload| DataVersion.bind(token, payload)),
            y_pos: self
                .y_pos
                .as_deref()
                .map(|payload| YPosition.bind(token, payload)),
        }
    }
}

// Keep the previous four-byte constant and 4 KiB expanded row formats.
// If any integer is absent, append a 1024-bit mask before compression.
// Older readers cannot inflate this larger row into their 4 KiB buffer
// and fall back to the source. The checksum covers the entire payload.
fn pack_optional_ints(row: &OptionalInts) -> Option<Box<[u8]>> {
    if !row.missing().is_empty() {
        return bounded_payload(row.0.as_ref());
    }
    let bytes = &row.0[..INT_BYTES];
    let values = bytes.as_chunks::<4>().0;
    if values.iter().all(|v| *v == values[0]) {
        return Some(Box::new(values[0]));
    }
    bounded_payload(bytes)
}

// Inhabited time can vary sharply around player builds, or grow nearly
// uniformly across adjacent chunks. Use the smaller lossless encoding.
const PLANES: u8 = 0;
const DELTAS: u8 = 1;

fn tagged_ticks(encoding: u8, bytes: &[u8]) -> Box<[u8]> {
    let mut payload = Vec::with_capacity(bytes.len() + 1);
    payload.push(encoding);
    payload.extend_from_slice(bytes);
    payload.into_boxed_slice()
}

fn pack_ticks(values: &Row) -> Option<Box<[u8]>> {
    let planes = pack_planes(values);
    // A small mostly constant row is already cheaper than a cache line.
    let (encoding, bytes) = if planes.as_ref().is_none_or(|p| p.len() > 64)
        && let Some(deltas) = pack_updates(values)
        && planes.as_ref().is_none_or(|p| deltas.len() < p.len())
    {
        (DELTAS, deltas)
    } else {
        (PLANES, planes?)
    };
    (bytes.len() + 33 <= MAX_BLOB).then(|| tagged_ticks(encoding, &bytes))
}

// Put bytes of equal significance together. Even a busy region normally
// has several completely zero planes. Preserve signed ticks exactly.
fn pack_planes(values: &Row) -> Option<Box<[u8]>> {
    let mut planes = [0; size_of::<Row>()];
    for (i, value) in values.iter().enumerate() {
        for (plane, byte) in value.to_le_bytes().into_iter().enumerate() {
            planes[plane * SLOTS + i] = byte;
        }
    }
    bounded_payload(&planes)
}

// Chunks in adjacent rows often share a save tick. Predict from the
// same X in the preceding row, or the left neighbor on the first row.
fn previous_update(row: &Row, i: usize) -> i64 {
    match i {
        0 => 0,
        1..32 => row[i - 1],
        _ => row[i - 32],
    }
}

// Keep the 1024 short differences contiguous for LZ4. Each i16::MIN
// marks one full-width difference in the tail, in slot order. Modular
// arithmetic preserves even transitions between the signed extremes.
const SHORT_BYTES: usize = SLOTS * size_of::<i16>();
const UPDATE_BYTES: usize = SHORT_BYTES + size_of::<Row>();

fn pack_updates(row: &Row) -> Option<Box<[u8]>> {
    let mut bytes = [0; UPDATE_BYTES];
    let (shorts, tail) = bytes.split_at_mut(SHORT_BYTES);
    let mut wide = tail.as_chunks_mut::<8>().0.iter_mut();
    for (i, short) in shorts.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let delta = row[i].wrapping_sub(previous_update(row, i));
        let code = i16::try_from(delta).unwrap_or(i16::MIN);
        *short = code.to_le_bytes();
        if code == i16::MIN {
            *wide.next()? = delta.to_le_bytes();
        }
    }
    let used = UPDATE_BYTES - wide.len() * 8;
    bounded_payload(&bytes[..used])
}

fn unpack_updates(payload: &[u8]) -> Option<Box<Row>> {
    let mut bytes = [0; UPDATE_BYTES];
    let n = decompress_into(payload, &mut bytes).ok()?;
    let (shorts, tail) = bytes[..n].split_at_checked(SHORT_BYTES)?;
    let (wide, extra) = tail.as_chunks::<8>();
    if !extra.is_empty() {
        return None;
    }
    let mut wide = wide.iter();
    let mut row = Box::new([0; SLOTS]);
    for (i, &short) in shorts.as_chunks::<2>().0.iter().enumerate() {
        let delta = match i16::from_le_bytes(short) {
            i16::MIN => {
                let value = i64::from_le_bytes(*wide.next()?);
                if i16::try_from(value).is_ok_and(|v| v != i16::MIN) {
                    return None;
                }
                value
            }
            value => i64::from(value),
        };
        row[i] = previous_update(&row, i).wrapping_add(delta);
    }
    (wide.len() == 0).then_some(row)
}

fn bounded_payload(bytes: &[u8]) -> Option<Box<[u8]>> {
    let payload = compress(bytes);
    if payload.len() + 32 > MAX_BLOB {
        return None;
    }
    Some(payload.into_boxed_slice())
}

#[derive(Default)]
pub(super) struct Store {
    rows: HashMap<(Region, Kind), Box<[u8]>>,
    bytes: usize,
}

// Store a single byte for uniform regions. A sorted list of at most 63
// slots beats the 128-byte bitmap. The high bit of its first slot marks
// a list of zeros, so mostly lit terrain costs as little as mostly dark.
const LIST_OF_ZEROS: u16 = 1 << 15;

fn pack_light(ones: &Mask) -> Box<[u8]> {
    let lit = ones.len() as usize;
    let count = lit.min(SLOTS - lit);
    if count == 0 {
        return Box::new([u8::from(lit != 0)]);
    }
    if count * size_of::<u16>() >= SLOTS / 8 {
        return bytemuck::cast_slice(&ones.0).into();
    }
    let zeros = count != lit;
    let slots = if zeros { ones.inverted() } else { *ones };
    let mut bytes = Vec::with_capacity(count * size_of::<u16>());
    let mut flag = if zeros { LIST_OF_ZEROS } else { 0 };
    for i in slots.indices() {
        bytes.extend_from_slice(&(flag | i as u16).to_le_bytes());
        flag = 0;
    }
    bytes.into_boxed_slice()
}

fn unpack_light(payload: &[u8]) -> Option<Mask> {
    match payload {
        [0] => Some(Mask::default()),
        [1] => Some(Mask::FULL),
        bytes if (2..SLOTS / 8).contains(&bytes.len()) => {
            let (words, extra) = bytes.as_chunks::<2>();
            if !extra.is_empty() {
                return None;
            }
            let zeros = u16::from_le_bytes(words[0]) & LIST_OF_ZEROS != 0;
            let mut slots = Mask::default();
            let mut next = 0;
            for (n, &word) in words.iter().enumerate() {
                let value = u16::from_le_bytes(word);
                let i = usize::from(if n == 0 {
                    value & !LIST_OF_ZEROS
                } else {
                    value
                });
                if !(next..SLOTS).contains(&i) {
                    return None;
                }
                slots.set(i, true);
                next = i + 1;
            }
            Some(if zeros { slots.inverted() } else { slots })
        }
        bytes if bytes.len() == SLOTS / 8 => {
            // Initial cache writers also used bitmaps for rare flags.
            let mask = Mask(bytemuck::pod_read_unaligned(bytes));
            (!mask.is_empty() && mask != Mask::FULL).then_some(mask)
        }
        _ => None,
    }
}

pub(super) fn matching_flags(ones: &Mask, active: Mask, matches: impl Fn(i64) -> bool) -> Mask {
    match (matches(0), matches(1)) {
        (false, true) => active.intersect(*ones),
        (true, false) => active.intersect(ones.inverted()),
        (true, true) => active,
        (false, false) => Mask::default(),
    }
}

impl Store {
    // Reserve space for each compressed column independently. A busy
    // region can have incompressible activity and still supply its stages.
    pub(super) fn reserve(&self, pending: &mut usize, packed: &mut Packed) {
        for part in [
            &mut packed.activity,
            &mut packed.status,
            &mut packed.data_version,
            &mut packed.last_update,
            &mut packed.light,
            &mut packed.y_pos,
        ] {
            if let Some(data) = part {
                let size = 32 + data.len();
                if self.bytes + *pending + size > BUDGET {
                    *part = None;
                } else {
                    *pending += size;
                }
            }
        }
    }

    pub(super) fn insert(&mut self, pos: Region, kind: Kind, token: &[u8], blob: &[u8]) {
        if blob.len() > MAX_BLOB || self.bytes + blob.len() > BUDGET {
            return;
        }
        let Some((digest, payload)) = blob.split_at_checked(32) else {
            return;
        };
        if payload.is_empty() {
            return;
        }
        let row = if digest == kind.checksum(token, payload) {
            if kind == Light && unpack_light(payload).is_none() {
                return;
            }
            payload.into()
        } else if kind == Activity
            && self.bytes + blob.len() < BUDGET
            && digest
                == Sha256::new()
                    .chain_update(b"inhabited-time-overlay-v2")
                    .chain_update(token)
                    .chain_update(payload)
                    .finalize()
                    .as_slice()
        {
            // Earlier verified rows have no encoding byte. Keep them
            // usable without rewriting the database on a read-only hit.
            tagged_ticks(PLANES, payload)
        } else {
            return;
        };
        self.bytes += 32 + row.len();
        self.rows.insert((pos, kind), row);
    }

    pub(super) fn remove(&mut self, pos: Region) {
        for kind in Kind::ALL {
            if let Some(payload) = self.rows.remove(&(pos, kind)) {
                // insert charges the checksum as well as the stored payload.
                self.bytes -= 32 + payload.len();
            }
        }
    }

    pub(super) fn missing(&self, pos: Region, needs: &Needs) -> Decoded {
        Decoded::new(|kind| {
            let requested = match kind {
                Activity => needs.activity,
                LastUpdate => needs.last_update,
                Light => needs.light,
                Status => needs.status,
                DataVersion => needs.data_version,
                YPosition => needs.y_pos,
            };
            requested && !self.rows.contains_key(&(pos, kind))
        })
    }

    pub(super) fn get(&self, pos: Region) -> Decoded {
        Decoded {
            activity: self.activity(pos),
            last_update: self.last_update(pos),
            light: self
                .rows
                .get(&(pos, Light))
                .and_then(|bytes| unpack_light(bytes))
                .map(Box::new),
            status: self.status(pos),
            data_version: self.optional_ints(pos, DataVersion),
            y_pos: self.optional_ints(pos, YPosition),
        }
    }

    fn optional_ints(&self, pos: Region, kind: Kind) -> Option<OptionalInts> {
        let payload = self.rows.get(&(pos, kind))?;
        let mut row = OptionalInts::new();
        if let Ok(constant) = <[u8; 4]>::try_from(payload.as_ref()) {
            row.0[..INT_BYTES].as_chunks_mut::<4>().0.fill(constant);
            return Some(row);
        }
        match decompress_into(payload, row.0.as_mut()).ok()? {
            INT_BYTES => row.0[INT_BYTES..].fill(0),
            OPTIONAL_BYTES => {
                let mask = row.missing();
                if mask.is_empty() || mask.indices().any(|i| row.value(i) != 0) {
                    return None;
                }
            }
            _ => return None,
        }
        Some(row)
    }

    fn status(&self, pos: Region) -> Option<Box<[u8; SLOTS]>> {
        let payload = self.rows.get(&(pos, Status))?;
        let mut codes = Box::new([0; SLOTS]);
        if decompress_into(payload, codes.as_mut()).ok()? != SLOTS
            || codes
                .iter()
                .any(|&code| usize::from(code) > 2 * STATUS_NAMES.len())
        {
            return None;
        }
        Some(codes)
    }

    pub(super) fn activity(&self, pos: Region) -> Option<Box<Row>> {
        let (&encoding, payload) = self.rows.get(&(pos, Activity))?.split_first()?;
        match encoding {
            DELTAS => return unpack_updates(payload),
            PLANES => (),
            _ => return None,
        }
        let mut planes = [0; size_of::<Row>()];
        if decompress_into(payload, &mut planes).ok()? != planes.len() {
            return None;
        }
        let mut row = Box::new([0; SLOTS]);
        for (i, value) in row.iter_mut().enumerate() {
            *value = i64::from_le_bytes(std::array::from_fn(|p| planes[p * SLOTS + i]));
        }
        Some(row)
    }

    pub(super) fn last_update(&self, pos: Region) -> Option<Box<Row>> {
        unpack_updates(self.rows.get(&(pos, LastUpdate))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_masks_are_canonical_and_bound_to_the_region() {
        let pos = Region(-1, 2);
        for ones in [
            Mask::default(),
            Mask::FULL,
            Mask([0x1234_5678_90ab_cdef; 16]),
        ] {
            let payload = pack_light(&ones);
            let uniform = ones == Mask::FULL || ones.is_empty();
            assert_eq!(payload.len(), if uniform { 1 } else { SLOTS / 8 });
            let blob = Light.bind(b"one", &payload);
            let mut store = Store::default();
            store.insert(pos, Light, b"two", &blob);
            store.insert(pos, Light, b"one", &Status.bind(b"one", &payload));
            assert!(store.rows.is_empty());
            store.insert(pos, Light, b"one", &blob);
            assert_eq!(store.get(pos).light.as_deref(), Some(&ones));
        }
        for bytes in [&[2u8][..], &[0; 127], &[0; 128], &[255; 128], &[1; 129]] {
            let mut store = Store::default();
            store.insert(pos, Light, b"one", &Light.bind(b"one", bytes));
            assert!(store.rows.is_empty());
        }
    }

    #[test]
    fn sparse_light_rows_round_trip_both_polarities_and_older_bitmaps() {
        for count in 1..=64 {
            let mut rare = Mask::default();
            for n in 0..count {
                rare.set((1023 + n * 31) % SLOTS, true);
            }
            for ones in [rare, rare.inverted()] {
                let payload = pack_light(&ones);
                assert_eq!(payload.len(), count * 2);
                assert_eq!(unpack_light(&payload), Some(ones));
                assert_eq!(unpack_light(bytemuck::cast_slice(&ones.0)), Some(ones));
            }
        }
        for bytes in [
            &[0, 4][..], // beyond slot 1023
            &[255, 255],
            &[0, 0, 1],
            &[0, 0, 0, 0],
            &[2, 128, 1, 0],
            &[0, 0, 1, 128],
        ] {
            assert!(unpack_light(bytes).is_none());
        }
    }

    #[test]
    fn loaded_and_pending_columns_share_the_same_budget() {
        let payload = pack_ticks(&[12; SLOTS]).unwrap();
        let size = Activity.bind(b"one", &payload).len();
        let store = Store {
            bytes: BUDGET - 2 * size,
            ..Store::default()
        };
        let mut queued = 0;
        let mut packed = Columns {
            activity: Some(payload.clone()),
            last_update: Some(payload.clone()),
            status: Some(payload.clone()),
            data_version: Some(payload.clone()),
            y_pos: Some(payload.clone()),
            light: Some(payload),
        };
        store.reserve(&mut queued, &mut packed);
        assert!(packed.activity.is_some() && packed.status.is_some());
        assert!(packed.data_version.is_none() && packed.last_update.is_none());
        store.reserve(&mut queued, &mut packed);
        assert!(packed.is_empty());
        assert_eq!(queued, 2 * size);
        // A full-width, high-entropy column must fall back to a scan.
        let mut state = 123456789u64;
        let noisy = std::array::from_fn(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as i64
        });
        assert!(pack_ticks(&noisy).is_none());
        assert!(pack_updates(&noisy).is_none());
    }

    #[test]
    fn invalidated_regions_release_only_their_own_columns() {
        let mut store = Store::default();
        let stale = Region(-1, 0);
        let kept = Region(0, -1);
        for kind in Kind::ALL {
            let blob = kind.bind(b"stamp", &[1]);
            for pos in [stale, kept] {
                store.insert(pos, kind, b"stamp", &blob);
            }
        }
        assert_eq!(store.bytes, 2 * Kind::ALL.len() * (32 + 1));
        store.remove(stale);
        store.remove(stale);
        assert_eq!(store.bytes, Kind::ALL.len() * (32 + 1));
        assert_eq!(store.rows.len(), Kind::ALL.len());
        assert!(store.rows.keys().all(|(pos, _)| *pos == kept));
    }

    #[test]
    fn save_tick_format_uses_the_chunk_above_and_keeps_wide_values_in_slot_order() {
        let mut row = [100_000; SLOTS];
        row[31] = 100_020;
        row[32] = 100_030;
        row[33] = 1;
        let packed = pack_updates(&row).unwrap();
        let mut encoded = [0; UPDATE_BYTES];
        let n = decompress_into(&packed, &mut encoded).unwrap();
        let (shorts, tail) = encoded[..n].split_at(SHORT_BYTES);
        let mut expected = [0i16; SLOTS];
        expected[0] = i16::MIN;
        expected[31] = 20;
        expected[32] = 30;
        expected[33] = i16::MIN;
        expected[63] = -20;
        expected[64] = -30;
        expected[65] = i16::MIN;
        assert_eq!(shorts, expected.map(i16::to_le_bytes).as_flattened());
        assert_eq!(
            tail,
            [100_000i64, -99_999, 99_999]
                .map(i64::to_le_bytes)
                .as_flattened()
        );
        assert_eq!(*unpack_updates(&packed).unwrap(), row);

        // A blob signed for the older byte planes must be a cache miss.
        let old = pack_planes(&[0; SLOTS]).unwrap();
        let mut blob = Sha256::new()
            .chain_update(b"last-update-overlay-deltas-v1")
            .chain_update(b"stamp")
            .chain_update(&old)
            .finalize()
            .to_vec();
        blob.extend_from_slice(&old);
        let mut store = Store::default();
        store.insert(Region(0, 0), LastUpdate, b"stamp", &blob);
        assert!(store.rows.is_empty());
    }

    #[test]
    fn save_ticks_use_canonical_escapes_and_exact_lengths() {
        let mut row = [0; SLOTS];
        for i in 0..SLOTS {
            let d = [-32769, -32768, -32767, 32767, 32768, 0][i % 6];
            row[i] = previous_update(&row, i).wrapping_add(d);
        }
        let packed = pack_updates(&row).unwrap();
        assert_eq!(*unpack_updates(&packed).unwrap(), row);
        // Every difference escapes, including the first and last.
        for i in 0..SLOTS {
            row[i] = previous_update(&row, i).wrapping_add(i64::MIN);
        }
        assert_eq!(*unpack_updates(&pack_updates(&row).unwrap()).unwrap(), row);
        let mut bytes = [0; UPDATE_BYTES + 1];
        for size in [
            SHORT_BYTES - 1,
            SHORT_BYTES + 1,
            SHORT_BYTES + 8,
            UPDATE_BYTES + 1,
        ] {
            assert!(unpack_updates(&compress(&bytes[..size])).is_none());
        }
        bytes[SHORT_BYTES - 2..SHORT_BYTES].copy_from_slice(&i16::MIN.to_le_bytes());
        for extra in 0..=8 {
            // The escape is truncated, or encodes zero noncanonically.
            assert!(unpack_updates(&compress(&bytes[..SHORT_BYTES + extra])).is_none());
        }
    }

    #[test]
    fn update_deltas_wrap_signed_extremes_and_never_decode_as_activity() {
        let pos = Region(2, -1);
        let values: Row = std::array::from_fn(|i| [i64::MIN, i64::MAX, -1, 0, 101][i % 5]);
        let input = Decoded {
            last_update: Some(Box::new(values)),
            ..Default::default()
        };
        let blob = input.pack().bind(b"one").last_update.unwrap();
        let mut store = Store::default();
        store.insert(pos, Activity, b"one", &blob);
        store.insert(pos, LastUpdate, b"two", &blob);
        assert!(store.rows.is_empty());
        store.insert(pos, LastUpdate, b"one", &blob);
        assert_eq!(*store.last_update(pos).unwrap(), values);
        store
            .rows
            .insert((pos, LastUpdate), compress(&[1; SLOTS]).into());
        assert!(store.last_update(pos).is_none());
    }

    #[test]
    fn activity_chooses_the_smaller_encoding_and_preserves_extreme_ticks() {
        let pos = Region(-3, 1);
        let mut smooth: Row = std::array::from_fn(|i| {
            let x = (i % 32) as i64;
            let z = (i / 32) as i64;
            (193 * x + 317 * z) % 12000
        });
        smooth[1] = i64::MIN;
        smooth[2] = i64::MAX;
        // A noisy high byte compresses well in planes but gives wide
        // differences across almost every neighboring pair.
        let mut state = 123456789u64;
        let mut abrupt: Row = std::array::from_fn(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state as i64) << 56
        });
        abrupt[1] = i64::MIN;
        abrupt[2] = i64::MAX;
        for (row, expected) in [([0; SLOTS], PLANES), (smooth, DELTAS), (abrupt, PLANES)] {
            let payload = pack_ticks(&row).unwrap();
            assert_eq!(payload[0], expected);
            assert!(payload.len() <= pack_planes(&row).unwrap().len() + 1);
            let mut store = Store::default();
            let blob = Activity.bind(b"stamp", &payload);
            store.insert(pos, Activity, b"stamp", &blob);
            assert_eq!(*store.activity(pos).unwrap(), row);
            store.remove(pos);
            assert_eq!(store.bytes, 0);
        }
        let mut store = Store::default();
        for bytes in [vec![DELTAS], vec![PLANES], vec![2, 0], vec![DELTAS, 0, 0]] {
            store.insert(pos, Activity, b"stamp", &Activity.bind(b"stamp", &bytes));
            assert!(store.activity(pos).is_none());
            store.remove(pos);
        }
    }

    #[test]
    fn earlier_verified_activity_rows_remain_readable_within_the_shared_budget() {
        let pos = Region(-1, 1);
        let row: Row = std::array::from_fn(|i| (i as i64 - 512) << 32);
        let bytes = pack_planes(&row).unwrap();
        let mut blob = Sha256::new()
            .chain_update(b"inhabited-time-overlay-v2")
            .chain_update(b"stamp")
            .chain_update(&bytes)
            .finalize()
            .to_vec();
        blob.extend_from_slice(&bytes);
        let mut store = Store::default();
        store.insert(pos, Activity, b"wrong", &blob);
        store.insert(pos, Activity, b"stamp", &blob[..blob.len() - 1]);
        assert!(store.rows.is_empty());
        store.bytes = BUDGET - blob.len();
        store.insert(pos, Activity, b"stamp", &blob);
        assert!(store.rows.is_empty());
        store.bytes -= 1;
        store.insert(pos, Activity, b"stamp", &blob);
        assert_eq!(store.bytes, BUDGET);
        assert_eq!(*store.activity(pos).unwrap(), row);
        store.remove(pos);
        assert_eq!(store.bytes, BUDGET - blob.len() - 1);
    }

    #[test]
    fn signed_ticks_are_bound_to_the_verified_layout_and_budget() {
        let pos = Region(2, -1);
        let mut values: Row = std::array::from_fn(|i| (i as i64 * 993) % 8571 - 3400);
        values[0] = i64::MIN;
        values[1023] = i64::MAX;
        let blob = Activity.bind(b"one", &pack_ticks(&values).unwrap());
        let mut store = Store::default();
        store.insert(pos, Activity, b"two", &blob);
        store.insert(pos, Activity, b"one", &blob[..blob.len() - 1]);
        store.insert(pos, Activity, b"one", &[0; MAX_BLOB + 1]);
        assert_eq!(store.bytes, 0);
        store.bytes = BUDGET - blob.len() + 1;
        store.insert(pos, Activity, b"one", &blob);
        assert!(store.activity(pos).is_none());
        store.bytes -= 1;
        store.insert(pos, Activity, b"one", &blob);
        assert_eq!(store.bytes, BUDGET);
        assert_eq!(*store.activity(pos).unwrap(), values);
        for len in [0, 19, size_of::<Row>() - 1, size_of::<Row>() + 1] {
            store.rows.insert(
                (pos, Activity),
                tagged_ticks(PLANES, &compress(&vec![0; len])),
            );
            assert!(store.activity(pos).is_none());
        }
    }

    #[test]
    fn version_rows_preserve_signed_ints_and_reject_invalid_lengths_and_kinds() {
        let pos = Region(-3, 5);
        let mut mixed = std::array::from_fn(|i| if i % 8 == 0 { 1343 } else { 3465 });
        mixed[0] = i32::MIN;
        mixed[1023] = i32::MAX;
        for values in [mixed, [3465; SLOTS], [-1; SLOTS]] {
            let mut row = OptionalInts::new();
            for (i, value) in values.into_iter().enumerate() {
                row.record(i, Some(value));
            }
            let payload = pack_optional_ints(&row).unwrap();
            assert_eq!(payload.len() == 4, values[0] == values[1]);
            let blob = DataVersion.bind(b"saved", &payload);
            let mut store = Store::default();
            store.insert(pos, Status, b"saved", &blob);
            store.insert(pos, Activity, b"saved", &blob);
            store.insert(pos, DataVersion, b"changed", &blob);
            assert!(store.rows.is_empty());
            store.insert(pos, DataVersion, b"saved", &blob);
            let decoded = store.optional_ints(pos, DataVersion).unwrap();
            let (actual, missing) = decoded.expand();
            assert_eq!(*actual, values.map(i64::from));
            assert!(missing.is_empty());
        }
        let mut store = Store::default();
        for len in [0, 31, SLOTS * 4 - 1, SLOTS * 4 + 1] {
            store
                .rows
                .insert((pos, DataVersion), compress(&vec![0; len]).into());
            assert!(store.optional_ints(pos, DataVersion).is_none());
        }
    }

    #[test]
    fn absent_versions_do_not_alias_signed_values_or_older_rows() {
        let mut input = OptionalInts::new();
        input.record(1, Some(i32::MIN));
        input.record(2, Some(i32::MAX));
        let mut mask = Mask::default();
        for i in [0, 63, 64, 511, 1023] {
            mask.set(i, true);
            input.record(i, None);
        }
        let payload = pack_optional_ints(&input).unwrap();
        assert_ne!(payload.len(), 4);
        assert!(decompress_into(&payload, &mut [0; INT_BYTES]).is_err());
        let pos = Region(7, -1);
        let mut store = Store::default();
        let mut blob = DataVersion.bind(b"layout", &payload);
        *blob.last_mut().unwrap() ^= 1;
        store.insert(pos, DataVersion, b"layout", &blob);
        assert!(store.optional_ints(pos, DataVersion).is_none());
        *blob.last_mut().unwrap() ^= 1;
        store.insert(pos, DataVersion, b"layout", &blob);
        let decoded = store.optional_ints(pos, DataVersion).unwrap();
        assert_eq!(decoded.missing(), mask);
        assert_eq!(decoded.0, input.0);
        assert_eq!(decoded.get(0), None);
        assert_eq!(decoded.get(1), Some(i64::from(i32::MIN)));
        assert_eq!(decoded.get(2), Some(i64::from(i32::MAX)));
        assert_eq!(decoded.get(3), Some(0));
        for i in 0..SLOTS {
            assert_eq!(decoded.get(i).is_none(), mask.contains(i));
        }

        let mut invalid = [0; OPTIONAL_BYTES];
        for len in [INT_BYTES + 1, OPTIONAL_BYTES - 1, OPTIONAL_BYTES] {
            store
                .rows
                .insert((pos, DataVersion), compress(&invalid[..len]).into());
            assert!(store.optional_ints(pos, DataVersion).is_none());
        }
        invalid[0] = 1;
        invalid[INT_BYTES] = 1;
        store
            .rows
            .insert((pos, DataVersion), compress(&invalid).into());
        assert!(store.optional_ints(pos, DataVersion).is_none());
    }

    #[test]
    fn stage_rows_require_correct_kind_range_length_and_layout() {
        let pos = Region(-2, 3);
        let source = std::array::from_fn(|i| (i % (2 * STATUS_NAMES.len() + 1)) as u8);
        let input = Decoded {
            status: Some(Box::new(source)),
            ..Default::default()
        };
        let blob = input.pack().bind(b"one").status.unwrap();
        assert_eq!(&blob[32..], compress(&source));
        let mut store = Store::default();
        store.insert(pos, Activity, b"one", &blob);
        store.insert(pos, Status, b"two", &blob);
        assert!(store.rows.is_empty());
        store.insert(pos, Status, b"one", &blob);
        assert_eq!(*store.status(pos).unwrap(), source);
        for bad in [vec![0; SLOTS - 1], vec![0; SLOTS + 1], vec![64; SLOTS]] {
            store.rows.insert((pos, Status), compress(&bad).into());
            assert!(store.status(pos).is_none());
        }
    }
}
