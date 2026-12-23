//! Deduplicate the states actually used in an edited section. Large palettes
//! often contain many different property combinations for just one block ID.
//! Index the full state and keep a single copy of the NBT in output order.
use crate::nbt_wire::same_tags;
use fastnbt::Value;
use hashbrown::HashTable;
use std::hash::{BuildHasher, RandomState};

pub(super) struct Palette {
    seed: RandomState,
    slots: HashTable<u16>,
    pub values: Vec<Value>,
    pub track_indices: bool,
}

impl Palette {
    pub fn new(max_states: usize) -> Self {
        Self {
            seed: RandomState::new(),
            slots: HashTable::with_capacity(if max_states == 1 {
                0
            } else {
                max_states.min(4096)
            }),
            values: Vec::new(),
            track_indices: false,
        }
    }

    pub fn insert(&mut self, value: Value) -> u16 {
        // At most one new state per position, hence at most 4,096 slots.
        let next = self.values.len() as u16;
        if self.slots.capacity() != 0 {
            match state_hash(&self.seed, &value) {
                None => self.track_indices = true,
                Some(hash) => {
                    let entry = self.slots.entry(
                        hash,
                        |&slot| same_tags(&self.values[usize::from(slot)], &value),
                        |&slot| {
                            state_hash(&self.seed, &self.values[usize::from(slot)])
                                .expect("only states with a known hash enter the table")
                        },
                    );
                    let slot = *entry.or_insert(next).get();
                    if slot != next {
                        return slot;
                    }
                }
            }
        }
        self.values.push(value);
        next
    }
}

// Compound key order is arbitrary, list order is significant. Hashes only
// narrow the search. same_tags always verifies the full candidate, including
// float bits. Empty lists have no element type in Value, so their owning
// states stay separate and the wire encoder restores each original type.
fn state_hash(seed: &RandomState, value: &Value) -> Option<u64> {
    Some(match value {
        Value::Compound(tags) => {
            let mut hash = 0u64;
            for (name, child) in tags {
                hash = hash.wrapping_add(seed.hash_one((name, state_hash(seed, child)?)));
            }
            hash
        }
        Value::List(items) => {
            if items.is_empty() {
                return None;
            }
            let mut hash = 0;
            for child in items {
                hash = seed.hash_one((hash, state_hash(seed, child)?));
            }
            hash
        }
        Value::String(s) => seed.hash_one(s),
        Value::Byte(n) => seed.hash_one(n),
        Value::Short(n) => seed.hash_one(n),
        Value::Int(n) => seed.hash_one(n),
        Value::Long(n) => seed.hash_one(n),
        Value::Float(n) => seed.hash_one(n.to_bits()),
        Value::Double(n) => seed.hash_one(n.to_bits()),
        Value::ByteArray(v) => seed.hash_one(&v[..]),
        Value::IntArray(v) => seed.hash_one(&v[..]),
        Value::LongArray(v) => seed.hash_one(&v[..]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn compound_order_is_irrelevant_and_collisions_are_verified() {
        let mut out = Palette::new(6);
        assert_eq!(out.insert(nbt!({"Name":"mod:cable", "a":1, "b":2})), 0);
        assert_eq!(out.insert(nbt!({"b":2, "a":1, "Name":"mod:cable"})), 0);
        let float = nbt!({"Name":"mod:cable","offset":0.0f32});
        let int = nbt!({"Name":"mod:cable","offset":0i32});
        assert_eq!(state_hash(&out.seed, &float), state_hash(&out.seed, &int));
        assert_eq!(out.insert(float), 1);
        assert_eq!(out.insert(int.clone()), 2);
        assert_eq!(out.insert(int), 2);
        assert!(!out.track_indices);
    }

    #[test]
    fn identical_empty_queues_can_have_distinct_wire_types() {
        let mut out = Palette::new(2);
        let state = nbt!({"Name":"mod:cable","extension":[{"jobs":[]}]});
        assert_eq!(out.insert(state.clone()), 0);
        assert_eq!(out.insert(state), 1);
        assert!(out.track_indices);
    }
}
