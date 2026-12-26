//! Bounded, independently recoverable metadata columns for verified terrain.
//! A search holds compressed rows and expands only those in use by a worker.
use super::{
    Fields, Needs,
    index::{self, Row},
    syntax::STATUS_NAMES,
};
use crate::selection::Region;
use lz4_flex::block::{compress, decompress_into};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::LazyLock};

const MAX_BLOB: usize = 4096;
const BUDGET: usize = 16 * 1024 * 1024;
const SLOTS: usize = 1024;

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) enum Kind {
    Activity,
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

pub(super) struct Columns<T> {
    pub(super) activity: Option<T>,
    pub(super) status: Option<T>,
    pub(super) data_version: Option<T>,
}

impl<T> Default for Columns<T> {
    fn default() -> Self {
        Self {
            activity: None,
            status: None,
            data_version: None,
        }
    }
}

impl<T> Columns<T> {
    pub(super) fn is_empty(&self) -> bool {
        self.activity.is_none() && self.status.is_none() && self.data_version.is_none()
    }

    pub(super) fn map<U>(self, mut f: impl FnMut(T) -> U) -> Columns<U> {
        Columns {
            activity: self.activity.map(&mut f),
            status: self.status.map(&mut f),
            data_version: self.data_version.map(f),
        }
    }
}

pub(super) type Decoded = Columns<Box<Row>>;
pub(super) type Packed = Columns<Box<[u8]>>;

impl Decoded {
    pub(super) fn all() -> Self {
        Self::new(true, true, true)
    }

    fn new(activity: bool, status: bool, data_version: bool) -> Self {
        Self {
            activity: activity.then(|| Box::new([0; SLOTS])),
            status: status.then(|| Box::new([0; SLOTS])),
            data_version: data_version.then(|| Box::new([0; SLOTS])),
        }
    }

    pub(super) fn take(&mut self, name: &str) -> Option<Box<Row>> {
        match name {
            "inhabitedtime" => self.activity.take(),
            "status" => self.status.take(),
            "dataversion" => self.data_version.take(),
            _ => None,
        }
    }

    pub(super) fn complete(&self, needs: &Needs) -> bool {
        (!needs.activity || self.activity.is_some())
            && (!needs.status || self.status.is_some())
            && (!needs.data_version || self.data_version.is_some())
    }

    pub(super) fn record(&mut self, i: usize, fields: &Fields) {
        if let Some(row) = &mut self.activity {
            if fields.overlay_version().is_some() {
                row[i] = fields.inhabited_time();
            } else {
                self.activity = None;
            }
        }
        // Missing and mistyped tags never match a comparison (including !=).
        // Never substitute a default or a layout hint for a stored TAG_Int.
        if let Some(row) = &mut self.data_version {
            if let Some(version) = fields.data_version() {
                row[i] = version.into();
            } else {
                self.data_version = None;
            }
        }
        if let Some(row) = &mut self.status {
            row[i] = fields.status().and_then(index::status_code).unwrap_or(0);
        }
    }

    pub(super) fn pack(self) -> Packed {
        Columns {
            activity: self.activity.as_deref().and_then(pack_activity),
            data_version: self.data_version.as_deref().and_then(pack_versions),
            status: self.status.map(|row| {
                let codes: [u8; SLOTS] = std::array::from_fn(|i| row[i] as u8);
                compress(&codes).into_boxed_slice()
            }),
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

// Most dense regions have a single version. Four bytes always mean a
// constant. A compressed 4096-byte row cannot fit into four bytes.
fn pack_versions(values: &Row) -> Option<Box<[u8]>> {
    if values.iter().all(|v| *v == values[0]) {
        return Some(Box::new(i32::try_from(values[0]).ok()?.to_le_bytes()));
    }
    let mut bytes = [0; SLOTS * 4];
    for (dest, &v) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(values) {
        *dest = i32::try_from(v).ok()?.to_le_bytes();
    }
    bounded_payload(&bytes)
}

// Put bytes of equal significance together. Even a busy region normally
// has several completely zero planes. Preserve signed ticks exactly.
fn pack_activity(values: &Row) -> Option<Box<[u8]>> {
    let mut planes = [0; size_of::<Row>()];
    for (i, value) in values.iter().enumerate() {
        for (plane, byte) in value.to_le_bytes().into_iter().enumerate() {
            planes[plane * SLOTS + i] = byte;
        }
    }
    bounded_payload(&planes)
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

impl Store {
    // Reserve space for each compressed column independently. A busy
    // region can have incompressible activity and still supply its stages.
    pub(super) fn reserve(&self, pending: &mut usize, packed: &mut Packed) {
        for part in [
            &mut packed.activity,
            &mut packed.status,
            &mut packed.data_version,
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
        {
            self.rows.insert((pos, kind), payload.into());
            self.bytes += blob.len();
        }
    }

    pub(super) fn missing(&self, pos: Region, needs: &Needs) -> Decoded {
        Decoded::new(
            needs.activity && !self.rows.contains_key(&(pos, Activity)),
            needs.status && !self.rows.contains_key(&(pos, Status)),
            needs.data_version && !self.rows.contains_key(&(pos, DataVersion)),
        )
    }

    pub(super) fn get(&self, pos: Region) -> Decoded {
        Decoded {
            activity: self.activity(pos),
            status: self.status(pos),
            data_version: self.versions(pos),
        }
    }

    fn versions(&self, pos: Region) -> Option<Box<Row>> {
        let payload = self.rows.get(&(pos, DataVersion))?;
        if let Ok(bytes) = payload.as_ref().try_into() {
            let version = i32::from_le_bytes(bytes);
            return Some(Box::new([i64::from(version); SLOTS]));
        }
        let mut bytes = [0; SLOTS * 4];
        if decompress_into(payload, &mut bytes).ok()? != bytes.len() {
            return None;
        }
        let mut row = Box::new([0; SLOTS]);
        for (value, bytes) in row.iter_mut().zip(bytes.as_chunks::<4>().0) {
            *value = i64::from(i32::from_le_bytes(*bytes));
        }
        Some(row)
    }

    fn status(&self, pos: Region) -> Option<Box<Row>> {
        let payload = self.rows.get(&(pos, Status))?;
        let mut codes = [0; SLOTS];
        if decompress_into(payload, &mut codes).ok()? != SLOTS
            || codes
                .iter()
                .any(|&code| usize::from(code) > 2 * STATUS_NAMES.len())
        {
            return None;
        }
        let mut row = Box::new([0; SLOTS]);
        for (value, code) in row.iter_mut().zip(codes) {
            *value = i64::from(code);
        }
        Some(row)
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loaded_and_pending_columns_share_the_same_budget() {
        let payload = pack_activity(&[12; SLOTS]).unwrap();
        let size = Activity.bind(b"one", &payload).len();
        let store = Store {
            bytes: BUDGET - 2 * size,
            ..Store::default()
        };
        let mut queued = 0;
        let mut packed = Columns {
            activity: Some(payload.clone()),
            status: Some(payload.clone()),
            data_version: Some(payload),
        };
        store.reserve(&mut queued, &mut packed);
        assert!(packed.activity.is_some() && packed.status.is_some());
        assert!(packed.data_version.is_none());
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
        assert!(pack_activity(&noisy).is_none());
    }

    #[test]
    fn signed_ticks_are_bound_to_the_verified_layout_and_budget() {
        let pos = Region(2, -1);
        let mut values: Row = std::array::from_fn(|i| (i as i64 * 993) % 8571 - 3400);
        values[0] = i64::MIN;
        values[1023] = i64::MAX;
        let blob = Activity.bind(b"one", &pack_activity(&values).unwrap());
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
        mixed[0] = i64::from(i32::MIN);
        mixed[1023] = i64::from(i32::MAX);
        for values in [mixed, [3465; SLOTS], [-1; SLOTS]] {
            let payload = pack_versions(&values).unwrap();
            assert_eq!(payload.len() == 4, values[0] == values[1]);
            let blob = DataVersion.bind(b"saved", &payload);
            let mut store = Store::default();
            store.insert(pos, Status, b"saved", &blob);
            store.insert(pos, Activity, b"saved", &blob);
            store.insert(pos, DataVersion, b"changed", &blob);
            assert!(store.rows.is_empty());
            store.insert(pos, DataVersion, b"saved", &blob);
            assert_eq!(*store.versions(pos).unwrap(), values);
        }
        let mut store = Store::default();
        for len in [0, 31, SLOTS * 4 - 1, SLOTS * 4 + 1] {
            store
                .rows
                .insert((pos, DataVersion), compress(&vec![0; len]).into());
            assert!(store.versions(pos).is_none());
        }
        assert!(pack_versions(&[i64::MAX; SLOTS]).is_none());
    }

    #[test]
    fn stage_rows_require_correct_kind_range_length_and_layout() {
        let pos = Region(-2, 3);
        let source = std::array::from_fn(|i| (i % (2 * STATUS_NAMES.len() + 1)) as i64);
        let input = Decoded {
            status: Some(Box::new(source)),
            ..Default::default()
        };
        let blob = input.pack().bind(b"one").status.unwrap();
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
