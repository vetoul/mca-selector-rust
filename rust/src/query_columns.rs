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
}
use Kind::*;

impl Kind {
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
            Activity => Sha256::new().chain_update(b"inhabited-time-overlay-v2"),
            LastUpdate => Sha256::new().chain_update(b"last-update-overlay-deltas-v2"),
            Light => Sha256::new().chain_update(b"light-populated-v1"),
            Status => STATUS.clone(),
            DataVersion => Sha256::new().chain_update(b"data-version-i32-v1"),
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
    pub(super) light: Option<L>,
}

impl<T, S, V, L> Default for Columns<T, S, V, L> {
    fn default() -> Self {
        Self {
            activity: None,
            last_update: None,
            status: None,
            data_version: None,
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
            && self.light.is_none()
    }
}

const VERSION_BYTES: usize = SLOTS * 4;
const OPTIONAL_BYTES: usize = VERSION_BYTES + SLOTS / 8;

// Collect and decompress directly in the on-disk representation. The
// general i64 index only needs a wider copy if it takes this column.
pub(super) struct Versions(Box<[u8; OPTIONAL_BYTES]>);

impl Versions {
    pub(super) fn new() -> Self {
        Self(Box::new([0; OPTIONAL_BYTES]))
    }

    // The scan visits each verified slot once. Missing has its own bit
    // because every signed integer, including zero, is a legal value.
    pub(super) fn record(&mut self, i: usize, value: Option<i32>) {
        if let Some(v) = value {
            self.0.as_chunks_mut::<4>().0[i] = v.to_le_bytes();
        } else {
            self.0[VERSION_BYTES + i / 8] |= 1 << (i % 8);
        }
    }

    fn value(&self, i: usize) -> i64 {
        i32::from_le_bytes(self.0.as_chunks::<4>().0[i]).into()
    }

    pub(super) fn get(&self, i: usize) -> Option<i64> {
        (self.0[VERSION_BYTES + i / 8] & (1 << (i % 8)) == 0).then(|| self.value(i))
    }

    fn missing(&self) -> Mask {
        let words = self.0[VERSION_BYTES..].as_chunks::<8>().0;
        Mask(std::array::from_fn(|i| u64::from_le_bytes(words[i])))
    }

    fn expand(&self) -> (Box<Row>, Mask) {
        (
            Box::new(std::array::from_fn(|i| self.value(i))),
            self.missing(),
        )
    }
}

pub(super) type Decoded = Columns<Box<Row>, Box<[u8; SLOTS]>, Versions, Box<Mask>>;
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
            data_version: wanted(DataVersion).then(Versions::new),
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
            data_version: self.data_version.as_ref().and_then(pack_versions),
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
        }
    }
}

// Keep the previous four-byte constant and 4 KiB expanded row formats.
// If any version is absent, append a 1024-bit mask before compression.
// Older readers cannot inflate this larger row into their 4 KiB buffer
// and fall back to the source. The checksum covers the entire payload.
fn pack_versions(row: &Versions) -> Option<Box<[u8]>> {
    if !row.missing().is_empty() {
        return bounded_payload(row.0.as_ref());
    }
    let bytes = &row.0[..VERSION_BYTES];
    let values = bytes.as_chunks::<4>().0;
    if values.iter().all(|v| *v == values[0]) {
        return Some(Box::new(values[0]));
    }
    bounded_payload(bytes)
}

// Put bytes of equal significance together. Even a busy region normally
// has several completely zero planes. Preserve signed ticks exactly.
fn pack_ticks(values: &Row) -> Option<Box<[u8]>> {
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

// Store one byte for uniform regions, otherwise one bit per absolute
// slot. Occupancy and coordinate exceptions are checked separately.
fn pack_light(ones: &Mask) -> Box<[u8]> {
    if ones.is_empty() {
        Box::new([0])
    } else if *ones == Mask::FULL {
        Box::new([1])
    } else {
        bytemuck::cast_slice(&ones.0).into()
    }
}

fn unpack_light(payload: &[u8]) -> Option<Mask> {
    match payload {
        [0] => Some(Mask::default()),
        [1] => Some(Mask::FULL),
        bytes if bytes.len() == SLOTS / 8 => {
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
        if let Some((digest, payload)) = blob.split_at_checked(32)
            && !payload.is_empty()
            && digest == kind.checksum(token, payload)
            && (kind != Light || unpack_light(payload).is_some())
        {
            self.rows.insert((pos, kind), payload.into());
            self.bytes += blob.len();
        }
    }

    pub(super) fn remove(&mut self, pos: Region) {
        for kind in [Activity, LastUpdate, Status, DataVersion, Light] {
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
            data_version: self.versions(pos),
        }
    }

    fn versions(&self, pos: Region) -> Option<Versions> {
        let payload = self.rows.get(&(pos, DataVersion))?;
        let mut row = Versions::new();
        if let Ok(constant) = <[u8; 4]>::try_from(payload.as_ref()) {
            row.0[..VERSION_BYTES].as_chunks_mut::<4>().0.fill(constant);
            return Some(row);
        }
        match decompress_into(payload, row.0.as_mut()).ok()? {
            VERSION_BYTES => row.0[VERSION_BYTES..].fill(0),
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
        let payload = self.rows.get(&(pos, Activity))?;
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
        for kind in [Activity, LastUpdate, Status, DataVersion, Light] {
            let blob = kind.bind(b"stamp", &[1]);
            for pos in [stale, kept] {
                store.insert(pos, kind, b"stamp", &blob);
            }
        }
        assert_eq!(store.bytes, 10 * (32 + 1));
        store.remove(stale);
        store.remove(stale);
        assert_eq!(store.bytes, 5 * (32 + 1));
        assert_eq!(store.rows.len(), 5);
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
        let old = pack_ticks(&[0; SLOTS]).unwrap();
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
            store
                .rows
                .insert((pos, Activity), compress(&vec![0; len]).into());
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
            let mut row = Versions::new();
            for (i, value) in values.into_iter().enumerate() {
                row.record(i, Some(value));
            }
            let payload = pack_versions(&row).unwrap();
            assert_eq!(payload.len() == 4, values[0] == values[1]);
            let blob = DataVersion.bind(b"saved", &payload);
            let mut store = Store::default();
            store.insert(pos, Status, b"saved", &blob);
            store.insert(pos, Activity, b"saved", &blob);
            store.insert(pos, DataVersion, b"changed", &blob);
            assert!(store.rows.is_empty());
            store.insert(pos, DataVersion, b"saved", &blob);
            let decoded = store.versions(pos).unwrap();
            let (actual, missing) = decoded.expand();
            assert_eq!(*actual, values.map(i64::from));
            assert!(missing.is_empty());
        }
        let mut store = Store::default();
        for len in [0, 31, SLOTS * 4 - 1, SLOTS * 4 + 1] {
            store
                .rows
                .insert((pos, DataVersion), compress(&vec![0; len]).into());
            assert!(store.versions(pos).is_none());
        }
    }

    #[test]
    fn absent_versions_do_not_alias_signed_values_or_older_rows() {
        let mut input = Versions::new();
        input.record(1, Some(i32::MIN));
        input.record(2, Some(i32::MAX));
        let mut mask = Mask::default();
        for i in [0, 63, 64, 511, 1023] {
            mask.set(i, true);
            input.record(i, None);
        }
        let payload = pack_versions(&input).unwrap();
        assert_ne!(payload.len(), 4);
        assert!(decompress_into(&payload, &mut [0; VERSION_BYTES]).is_err());
        let pos = Region(7, -1);
        let mut store = Store::default();
        let mut blob = DataVersion.bind(b"layout", &payload);
        *blob.last_mut().unwrap() ^= 1;
        store.insert(pos, DataVersion, b"layout", &blob);
        assert!(store.versions(pos).is_none());
        *blob.last_mut().unwrap() ^= 1;
        store.insert(pos, DataVersion, b"layout", &blob);
        let decoded = store.versions(pos).unwrap();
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
        for len in [VERSION_BYTES + 1, OPTIONAL_BYTES - 1, OPTIONAL_BYTES] {
            store
                .rows
                .insert((pos, DataVersion), compress(&invalid[..len]).into());
            assert!(store.versions(pos).is_none());
        }
        invalid[0] = 1;
        invalid[VERSION_BYTES] = 1;
        store
            .rows
            .insert((pos, DataVersion), compress(&invalid).into());
        assert!(store.versions(pos).is_none());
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
