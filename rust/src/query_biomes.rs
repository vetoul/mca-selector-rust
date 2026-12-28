//! Numeric biome grids are read once per chunk. Resolve aliases once per filter.
//! Byte columns use 255 for invalid, while integer grids keep -1 and 255 distinct.
use super::{Op, Record, get, short};
use crate::legacy::{self, BiomeGrid};
use fastnbt::Value;
use std::collections::HashSet;

#[derive(Default, PartialEq)]
pub(super) struct Ids {
    vanilla: [u64; 4],
    extra: Option<HashSet<i32>>,
}

impl Ids {
    fn insert(&mut self, id: i32) {
        if let Ok(byte) = u8::try_from(id) {
            self.vanilla[usize::from(byte >> 6)] |= 1 << (byte & 63);
        } else {
            self.extra.get_or_insert_with(HashSet::new).insert(id);
        }
    }

    pub(super) fn read(grid: BiomeGrid<'_>) -> Self {
        match grid {
            BiomeGrid::Columns(values) => Self::from_rows(values, |v| i32::from(v as u8)),
            BiomeGrid::Cells(values) => Self::from_rows(values, |v| v),
            BiomeGrid::Encoded(values) => Self::from_rows(values, i32::from_be_bytes),
        }
    }

    // Columns have 16 entries across, and one 3D layer is 4 × 4.
    // A repeated row contributes no new IDs even if it mixes biomes.
    fn from_rows<T: Copy + Eq>(values: &[T], id: impl Fn(T) -> i32) -> Self {
        let mut ids = Self::default();
        let (rows, tail) = values.as_chunks::<16>();
        debug_assert!(tail.is_empty(), "validated grid");
        for repeated in rows.chunk_by(|a, b| a == b) {
            for run in repeated[0].chunk_by(|a, b| a == b) {
                ids.insert(id(run[0]));
            }
        }
        ids
    }

    fn subset(&self, found: &Self) -> bool {
        self.vanilla
            .iter()
            .zip(found.vanilla)
            .all(|(&a, b)| a & !b == 0)
            && self
                .extra
                .as_ref()
                .is_none_or(|a| found.extra.as_ref().is_some_and(|b| a.is_subset(b)))
    }

    fn intersects(&self, found: &Self) -> bool {
        self.vanilla
            .iter()
            .zip(found.vanilla)
            .any(|(&a, b)| a & b != 0)
            || self
                .extra
                .as_ref()
                .zip(found.extra.as_ref())
                .is_some_and(|(a, b)| !a.is_disjoint(b))
    }
}

pub(super) struct Filter {
    names: Vec<String>,
    cells: Ids,
    columns: Ids,
    unknown: bool,
    single: Option<i32>,
}

impl Filter {
    pub(super) fn new(names: Vec<String>) -> Self {
        let mut cells = Ids::default();
        let mut columns = Ids::default();
        let mut unknown = false;
        let mut single = None;
        for name in &names {
            if let Some(id) = legacy::biome_id(name) {
                cells.insert(id);
                columns.insert(if id == -1 { 255 } else { id });
                if names.len() == 1 {
                    single = Some(id);
                }
            } else {
                unknown = true;
            }
        }
        Self {
            names,
            cells,
            columns,
            unknown,
            single,
        }
    }

    pub(super) fn direct(&self, op: Op, grid: &BiomeGrid<'_>) -> Option<bool> {
        if self.names.len() != 1 {
            return None;
        }
        let exact = matches!(op, Op::Eq | Op::Ne);
        let hit = self.single.is_some_and(|id| grid.matches(id, exact));
        Some(hit != matches!(op, Op::Ne | Op::None))
    }

    fn numeric(&self, op: Op, found: &Ids, columns: bool) -> bool {
        let wanted = if columns { &self.columns } else { &self.cells };
        match op {
            Op::Any => wanted.intersects(found),
            Op::All | Op::None => (op == Op::All) == (!self.unknown && wanted.subset(found)),
            Op::Eq | Op::Ne => (op == Op::Eq) == (!self.unknown && wanted == found),
            _ => unreachable!("biome comparator"),
        }
    }

    pub(super) fn matches(&self, op: Op, r: &Record<'_>) -> bool {
        if let Some((found, columns)) = &r.legacy_biomes {
            return self.numeric(op, found, *columns);
        }
        let wanted = &self.names;
        if matches!(op, Op::All | Op::Any | Op::None)
            && wanted.len() <= 4
            && let Some(p) = r.palettes
        {
            return op.names(
                wanted,
                |name| {
                    legacy::palette_biome(name, p.version)
                        .is_some_and(|id| p.biomes.iter().any(|e| short(e.as_str()) == id))
                },
                || unreachable!("membership does not need equality"),
            );
        }
        let found = r.names("biome");
        let version = r
            .palettes
            .as_ref()
            .map(|p| p.version)
            .or_else(|| {
                r.root
                    .as_deref()
                    .and_then(|v| get(v, "DataVersion"))
                    .and_then(Value::as_i64)
            })
            .unwrap_or_default();
        op.names(
            wanted,
            |s| legacy::palette_biome(s, version).is_some_and(|n| found.contains(n)),
            || {
                found.iter().all(|&n| {
                    wanted
                        .iter()
                        .any(|s| legacy::palette_biome(s, version) == Some(n))
                })
            },
        )
    }
}

#[cfg(test)]
impl Filter {
    fn reference(&self, op: Op, grid: BiomeGrid<'_>) -> bool {
        let columns = matches!(grid, BiomeGrid::Columns(_));
        let found = grid.distinct();
        let resolve = |s: &str| match legacy::biome_id(s) {
            Some(-1) if columns => Some(255),
            other => other,
        };
        op.names(
            &self.names,
            |s| resolve(s).is_some_and(|id| found.contains(&id)),
            || {
                found
                    .iter()
                    .all(|&id| self.names.iter().any(|s| resolve(s) == Some(id)))
            },
        )
    }

    fn evaluate(&self, op: Op, grid: BiomeGrid<'_>) -> bool {
        let columns = matches!(grid, BiomeGrid::Columns(_));
        self.direct(op, &grid)
            .unwrap_or_else(|| self.numeric(op, &Ids::read(grid), columns))
    }
}

#[test]
fn numeric_sets_preserve_signed_ids_aliases_and_incomplete_matches() {
    use fastnbt::{ByteArray, IntArray};
    let mut cases = Vec::new();
    for sample in [
        &[-1][..],
        &[255],
        &[255, -1],
        &[1, 3, 1, 3],
        &[3, 255, 1],
        &[63, 64, 127, 128, 191, 192, 255, 0],
        &[i32::MIN, 256, i32::MAX, 3, -2],
    ] {
        cases.push(Value::ByteArray(ByteArray::new(
            sample
                .iter()
                .copied()
                .cycle()
                .take(256)
                .map(|n| n as i8)
                .collect(),
        )));
        cases.push(Value::IntArray(IntArray::new(
            sample.iter().copied().cycle().take(1024).collect(),
        )));
    }
    for input in [
        "invalid",
        "invalid,255",
        "255",
        "plains,3,extreme_hills",
        "plains,invalid,3",
        "minecraft:plains,mod:snow",
        "unknown,mod:snow",
        "-2,3,256",
        "-2147483648,256,2147483647,3,-2",
        "63,64,127,128,191,192,255,0",
    ] {
        let filter = Filter::new(input.split(',').map(str::to_owned).collect());
        for op in [Op::Eq, Op::Ne, Op::All, Op::None, Op::Any] {
            for data in &cases {
                let grid = BiomeGrid::read(data).unwrap();
                let expected = filter.reference(op, grid);
                assert_eq!(expected, filter.evaluate(op, grid), "{op:?} {input}");
                if let BiomeGrid::Cells(ids) = grid {
                    let bytes: Vec<_> = ids.iter().copied().map(i32::to_be_bytes).collect();
                    assert_eq!(
                        expected,
                        filter.evaluate(op, BiomeGrid::Encoded(&bytes)),
                        "encoded {op:?} {input}"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
pub(super) fn measure_multiple(grids: &[Value]) {
    use std::{hint::black_box, time::Instant};
    for (op, names) in [
        (Op::Any, "lukewarm_ocean,mountains"),
        (Op::All, "lukewarm_ocean,ocean"),
        (Op::Eq, "lukewarm_ocean,deep_lukewarm_ocean"),
        (Op::None, "plains,3,forest,river"),
    ] {
        let filter = Filter::new(names.split(',').map(str::to_owned).collect());
        let mut times = [vec![], vec![]];
        let mut count = 0;
        for round in 0..=30 {
            let mut results = [Vec::new(), Vec::new()];
            for k in [round % 2, 1 - round % 2] {
                let start = Instant::now();
                results[k] = black_box(grids)
                    .iter()
                    .map(|data| {
                        let grid = BiomeGrid::read(data).unwrap();
                        if k == 0 {
                            filter.reference(op, grid)
                        } else {
                            filter.evaluate(op, grid)
                        }
                    })
                    .collect();
                let elapsed = start.elapsed();
                if round > 0 {
                    times[k].push(elapsed);
                }
            }
            assert_eq!(results[0], results[1]);
            count = results[0].iter().filter(|&&hit| hit).count();
        }
        let [set, mask] = times.map(|mut t| {
            t.sort_unstable();
            (t[14] + t[15]) / 2
        });
        println!("{names} {op:?} hits={count} set={set:?} mask={mask:?}");
    }
}
