//! A compiled name table per block or entity filter or biome naming era. Each slot
//! represents one distinct name. Only exact matches reject extra entries.
use super::{Op, Record, get, list};
use crate::legacy;
use hashbrown::HashMap;
use std::{collections::HashSet, sync::OnceLock};

pub(super) struct Blocks {
    // Numeric chunks need the original names for metadata and tile lookups.
    pub(super) names: Vec<String>,
    named: PaletteSet,
    // Only exact numeric matches that contain every requested name need
    // the reverse check. Share its masks across chunks and Rayon workers.
    allowed: OnceLock<Box<legacy::AllowedStates>>,
}

impl Blocks {
    pub(super) fn new(op: Op, names: Vec<String>) -> Self {
        Self {
            named: PaletteSet::identifiers(op, &names),
            allowed: OnceLock::new(),
            names,
        }
    }

    pub(super) fn matches(&self, op: Op, r: &Record<'_>) -> bool {
        if let Some(found) = &r.legacy_blocks {
            return op.names(
                &self.names,
                // Numeric IDs represent registered blocks. A literal such as
                // 'stone' can only occur in a palette with stored names.
                |s| {
                    s.starts_with("minecraft:")
                        && match op {
                            Op::Eq | Op::Ne => found.contains_exact_name(s),
                            _ => found.contains_name(s),
                        }
                },
                || {
                    let allowed = self
                        .allowed
                        .get_or_init(|| legacy::AllowedStates::new(&self.names));
                    found.covered_by(allowed, &self.names)
                },
            );
        }
        if let Some(p) = r.palettes {
            return self
                .named
                .matches(op, p.blocks.iter().map(|name| name.as_str()));
        }
        let sections = r
            .body()
            .and_then(|body| get(body, "sections").or_else(|| get(body, "Sections")));
        let found = list(sections).iter().flat_map(|section| {
            let entries = get(section, "block_states")
                .and_then(|b| get(b, "palette"))
                .or_else(|| get(section, "Palette"));
            list(entries).iter().filter_map(crate::blocks::name)
        });
        self.named.matches(op, found)
    }
}

pub(super) struct PaletteSet {
    slots: Slots,
    unresolved: bool,
}

enum Slots {
    Few(Vec<Box<str>>),
    // Only the query supplies keys. Stored names probe this table without
    // inserting anything, and each hit compares the full identifier.
    Many(HashMap<Box<str>, usize>),
}

impl PaletteSet {
    pub(super) fn identifiers(op: Op, names: &[String]) -> Self {
        let mut table = Self::compile(names, |name| Some(name.into()));
        // Exact identifiers require both membership and the original count.
        // A duplicate cannot stand in for a missing name. Numeric biomes
        // have separate rules because multiple IDs may map to one name.
        table.unresolved = matches!(op, Op::Eq | Op::Ne) && table.len() != names.len();
        table
    }

    pub(super) fn biomes(names: &[String], version: i64) -> Self {
        Self::compile(names, |s| legacy::palette_biome(s, version))
    }

    fn len(&self) -> usize {
        match &self.slots {
            Slots::Few(names) => names.len(),
            Slots::Many(ids) => ids.len(),
        }
    }

    fn compile(names: &[String], resolve: impl Fn(&str) -> Option<Box<str>>) -> Self {
        let mut unresolved = false;
        let resolved = names.iter().filter_map(|name| {
            let value = resolve(name);
            unresolved |= value.is_none();
            value
        });
        let slots = if names.len() <= 4 {
            let mut few = resolved.collect::<Vec<_>>();
            few.sort_unstable();
            few.dedup();
            Slots::Few(few)
        } else {
            let mut many = HashMap::new();
            for name in resolved {
                let next = many.len();
                many.entry(name).or_insert(next);
            }
            Slots::Many(many)
        };
        Self { slots, unresolved }
    }

    pub(super) fn matches<'a>(&self, op: Op, found: impl Iterator<Item = &'a str>) -> bool {
        // Missing numeric biome IDs cannot satisfy contains or equality,
        // but the other names can still satisfy intersects.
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
        _ => unreachable!("palette comparator"),
    }
}
