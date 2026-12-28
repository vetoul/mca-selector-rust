//! Compiled biome names for one era of numeric-to-palette conversions.
//! Duplicate names and numeric aliases occupy the same slot. Only exact
//! comparisons reject entries outside the requested set.
use super::{Op, legacy};
use std::collections::{HashMap, HashSet};

pub(super) struct PaletteSet {
    slots: Slots,
    unresolved: bool,
}

enum Slots {
    Few(Vec<Box<str>>),
    Many(HashMap<Box<str>, usize>),
}

impl PaletteSet {
    pub(super) fn new(names: &[String], version: i64) -> Self {
        let mut unresolved = false;
        let resolved = names.iter().filter_map(|name| {
            let value = legacy::palette_biome(name, version);
            unresolved |= value.is_none();
            value
        });
        let slots = if names.len() <= 4 {
            let mut few = resolved.map(Box::from).collect::<Vec<Box<str>>>();
            few.sort_unstable();
            few.dedup();
            Slots::Few(few)
        } else {
            let mut many = HashMap::new();
            for name in resolved {
                let next = many.len();
                many.entry(Box::from(name)).or_insert(next);
            }
            Slots::Many(many)
        };
        Self { slots, unresolved }
    }

    pub(super) fn matches<'a>(&self, op: Op, found: impl Iterator<Item = &'a str>) -> bool {
        // An unregistered numeric ID cannot satisfy contains or exact
        // equality, but the other names can still satisfy intersects.
        if self.unresolved && op != Op::Any {
            return matches!(op, Op::Ne | Op::None);
        }
        match &self.slots {
            Slots::Few(names) if names.len() == 1 => {
                let wanted = names[0].as_ref();
                let mut found = found;
                if matches!(op, Op::Eq | Op::Ne) {
                    let exact = found.next() == Some(wanted) && found.all(|s| s == wanted);
                    return exact == (op == Op::Eq);
                }
                found.any(|s| s == wanted) != (op == Op::None)
            }
            Slots::Few(names) => compare(op, found, names.len(), |s| {
                names.iter().position(|name| &**name == s)
            }),
            Slots::Many(ids) => compare(op, found, ids.len(), |s| ids.get(s).copied()),
        }
    }
}

fn compare<'a>(
    op: Op,
    found: impl Iterator<Item = &'a str>,
    mut remaining: usize,
    lookup: impl Fn(&str) -> Option<usize>,
) -> bool {
    let exact = matches!(op, Op::Eq | Op::Ne);
    let mut seen = 0u64;
    // Allocate only for a hit outside the first 64 slots, even when a
    // very long filter is used on chunks with just one biome.
    let mut extra = None;
    for name in found {
        let Some(slot) = lookup(name) else {
            if exact {
                return op == Op::Ne;
            }
            continue;
        };
        if op == Op::Any {
            return true;
        }
        let fresh = if slot < u64::BITS as usize {
            let bit = 1u64 << slot;
            let new = seen & bit == 0;
            seen |= bit;
            new
        } else {
            extra.get_or_insert_with(HashSet::new).insert(slot)
        };
        if fresh {
            remaining -= 1;
            if remaining == 0 && !exact {
                return op == Op::All;
            }
        }
    }
    match op {
        Op::Any => false,
        Op::All | Op::Eq => remaining == 0,
        Op::None | Op::Ne => remaining != 0,
        _ => unreachable!("biome comparator"),
    }
}
