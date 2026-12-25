//! Reuse activity read by complete filter scans and map tiles. Keep the
//! compressed rows bounded and unpack them on the querying worker only.
use super::index::Row;
use crate::selection::Region;
use lz4_flex::block::{compress, decompress_into};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

const MAX_BLOB: usize = 4096;
const BUDGET: usize = 16 * 1024 * 1024;
const SLOTS: usize = 1024;

fn checksum(token: &[u8], payload: &[u8]) -> [u8; 32] {
    Sha256::new()
        .chain_update(b"inhabited-time-v1")
        .chain_update(token)
        .chain_update(payload)
        .finalize()
        .into()
}

// Put bytes of equal significance together. Even a busy region normally
// has several completely zero planes. Preserve signed ticks exactly.
pub(super) fn pack(values: &Row) -> Option<Box<[u8]>> {
    let mut planes = [0; size_of::<Row>()];
    for (i, value) in values.iter().enumerate() {
        for (plane, byte) in value.to_le_bytes().into_iter().enumerate() {
            planes[plane * SLOTS + i] = byte;
        }
    }
    let payload = compress(&planes);
    if payload.len() + 32 > MAX_BLOB {
        return None;
    }
    Some(payload.into_boxed_slice())
}

// The worker can compress each column immediately. Only bind the final
// payload to its file and exception mask once the scan has succeeded.
pub(super) fn bind(token: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut blob = Vec::with_capacity(32 + payload.len());
    blob.extend_from_slice(&checksum(token, payload));
    blob.extend_from_slice(payload);
    blob
}

#[derive(Default)]
pub(super) struct Store {
    rows: HashMap<Region, Box<[u8]>>,
    bytes: usize,
}

impl Store {
    // Loaded and newly scanned rows share one budget. Count the checksum
    // here even though workers defer binding the payload until commit.
    pub(super) fn reserve(&self, pending: &mut usize, payload: &[u8]) -> bool {
        let size = 32 + payload.len();
        if self.bytes + *pending + size > BUDGET {
            return false;
        }
        *pending += size;
        true
    }

    // The caller already verified the file, occupancy and exception bits.
    // A damaged or transplanted activity row cannot invalidate that proof.
    pub(super) fn insert(&mut self, pos: Region, token: &[u8], blob: &[u8]) {
        if blob.len() > MAX_BLOB || self.bytes + blob.len() > BUDGET {
            return;
        }
        if let Some((digest, payload)) = blob.split_at_checked(32)
            && !payload.is_empty()
            && digest == checksum(token, payload)
        {
            self.rows.insert(pos, payload.into());
            self.bytes += blob.len();
        }
    }

    pub(super) fn contains(&self, pos: Region) -> bool {
        self.rows.contains_key(&pos)
    }

    pub(super) fn get(&self, pos: Region) -> Option<Box<Row>> {
        let payload = self.rows.get(&pos)?;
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
    fn loaded_and_pending_activity_share_the_same_budget() {
        let payload = pack(&[12; SLOTS]).unwrap();
        let size = bind(b"one", &payload).len();
        let store = Store {
            bytes: BUDGET - 2 * size,
            ..Store::default()
        };
        let mut queued = 0;
        assert!(store.reserve(&mut queued, &payload));
        assert!(store.reserve(&mut queued, &payload));
        assert!(!store.reserve(&mut queued, &payload));
        assert_eq!(queued, 2 * size);
        // A full-width, high-entropy column must fall back to a scan.
        let mut state = 123456789u64;
        let noisy = std::array::from_fn(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as i64
        });
        assert!(pack(&noisy).is_none());
    }

    #[test]
    fn signed_ticks_are_bound_to_the_verified_layout_and_budget() {
        let pos = Region(2, -1);
        let mut values: Row = std::array::from_fn(|i| (i as i64 * 993) % 8571 - 3400);
        values[0] = i64::MIN;
        values[1023] = i64::MAX;
        let blob = bind(b"one", &pack(&values).unwrap());
        let mut store = Store::default();
        store.insert(pos, b"two", &blob);
        store.insert(pos, b"one", &blob[..blob.len() - 1]);
        store.insert(pos, b"one", &[0; MAX_BLOB + 1]);
        assert_eq!(store.bytes, 0);
        store.bytes = BUDGET - blob.len() + 1;
        store.insert(pos, b"one", &blob);
        assert!(store.get(pos).is_none());
        store.bytes -= 1;
        store.insert(pos, b"one", &blob);
        assert_eq!(store.bytes, BUDGET);
        assert_eq!(*store.get(pos).unwrap(), values);
        for len in [0, 19, size_of::<Row>() - 1, size_of::<Row>() + 1] {
            store.rows.insert(pos, compress(&vec![0; len]).into());
            assert!(store.get(pos).is_none());
        }
    }
}
