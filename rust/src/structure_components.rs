//! Connected components of verified structure links. Each occupied slot in
//! a participating region gets a dense node number. A region with only a
//! few chunks does not need 1,024 parent entries.
use super::{Index, Progress, check};
use crate::selection::{Mask, Region, Selection};
use anyhow::{Context, Result, ensure};
use std::collections::{BTreeMap, HashMap};

struct Page {
    first: usize,
    mask: Mask,
    before: [u16; 16],
}

impl Page {
    fn new(mask: Mask, parent: &mut Vec<isize>) -> Self {
        let first = parent.len();
        let mut count = 0;
        let before = mask.0.map(|word| {
            let previous = count;
            count += word.count_ones() as u16;
            previous
        });
        parent.resize(first + usize::from(count), -1);
        Self {
            first,
            mask,
            before,
        }
    }

    fn node(&self, i: usize) -> usize {
        let lower_bits = (1u64 << (i % 64)) - 1;
        let rank = (self.mask.0[i / 64] & lower_bits).count_ones();
        self.first + usize::from(self.before[i / 64]) + rank as usize
    }
}

#[derive(Default)]
struct Components {
    pages: Vec<(Region, Page)>,
    locations: HashMap<Region, usize>,
    recent: usize,
    // Roots hold the negative component size. Other entries are parent
    // indexes. Union by size keeps the paths short even on long chains.
    parent: Vec<isize>,
}

fn root(parent: &mut [isize], mut i: usize) -> usize {
    while parent[i] >= 0 {
        let next = parent[i] as usize;
        if parent[next] >= 0 {
            parent[i] = parent[next];
        }
        i = next;
    }
    i
}

impl Components {
    fn node(&mut self, packed: i64, regions: &BTreeMap<Region, Mask>) -> Result<usize> {
        use std::collections::hash_map::Entry;
        let (r, i) = Region::at(packed as i32, (packed >> 32) as i32);
        // Links arrive grouped by source region and most targets are
        // nearby. Reuse that page without hashing both ends of every edge.
        if self.pages.get(self.recent).is_none_or(|(pos, _)| *pos != r) {
            self.recent = match self.locations.entry(r) {
                Entry::Occupied(entry) => *entry.get(),
                Entry::Vacant(entry) => {
                    let mask = regions.get(&r).context("Missing structure region")?;
                    let index = self.pages.len();
                    self.pages.push((r, Page::new(*mask, &mut self.parent)));
                    entry.insert(index);
                    index
                }
            };
        }
        let page = &self.pages[self.recent].1;
        ensure!(page.mask.contains(i), "Missing structure chunk");
        Ok(page.node(i))
    }

    fn join(&mut self, left: usize, right: usize) {
        let mut a = root(&mut self.parent, left);
        let mut b = root(&mut self.parent, right);
        if a == b {
            return;
        }
        if self.parent[a] > self.parent[b] {
            std::mem::swap(&mut a, &mut b);
        }
        self.parent[a] += self.parent[b];
        self.parent[b] = a as isize;
    }

    fn expand(mut self, seed: &Selection, progress: &Progress) -> Result<Selection> {
        let mut touched = vec![false; self.parent.len()];
        for (r, page) in &self.pages {
            check(progress)?;
            for i in seed.mask(*r).intersect(page.mask).indices() {
                touched[root(&mut self.parent, page.node(i))] = true;
            }
        }
        let mut result = seed.clone();
        for (r, page) in self.pages {
            check(progress)?;
            let mut mask = seed.mask(r);
            for (j, i) in page.mask.indices().enumerate() {
                if touched[root(&mut self.parent, page.first + j)] {
                    mask.set(i, true);
                }
            }
            result.set_mask(r, mask);
        }
        check(progress)?;
        Ok(result)
    }
}

impl Index {
    pub(super) fn connected(
        self,
        regions: &BTreeMap<Region, Mask>,
        seed: &Selection,
        progress: &Progress,
    ) -> Result<Selection> {
        // Two directions of a sorted edge cost 32 bytes. When there are
        // fewer than one link per eight chunks even that full graph needs
        // at most four bytes per chunk. Avoid allocating dense pages for
        // the common case of scattered structures in populated regions.
        let references: usize = self.families.values().map(|f| f.references.len()).sum();
        let generated: u64 = regions.values().map(|mask| u64::from(mask.len())).sum();
        if self.pieces.is_empty() && references as u64 <= generated / 8 {
            return self.expand(seed, progress);
        }
        let mut components = Components::default();
        for family in self.families.into_values() {
            check(progress)?;
            for (i, (from, to)) in family.references.into_iter().enumerate() {
                if i % 4096 == 0 {
                    check(progress)?;
                }
                // An unrelated structure at the same location does not
                // validate a reference. Require this exact family.
                if family.starts.contains(&to) {
                    let left = components.node(from, regions)?;
                    let right = components.node(to, regions)?;
                    components.join(left, right);
                }
            }
        }
        // Add piece overlaps directly to the same components. No adjacency
        // array proportional to the area of a structure is necessary.
        for piece in self.pieces {
            check(progress)?;
            let start = components.node(piece.start, regions)?;
            piece.visit(regions, progress, |chunk| {
                let other = components.node(chunk, regions)?;
                components.join(start, other);
                Ok(())
            })?;
        }
        components.expand(seed, progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structures::packed;
    use std::time::Instant;

    #[test]
    fn agrees_with_sorted_graph_on_sparse_and_inverted_selections() -> Result<()> {
        let mut state = 71u64;
        let mut random = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            (state >> 32) as usize
        };
        let mut regions = BTreeMap::new();
        let mut chunks = Vec::new();
        for x in -7..=7 {
            let r = Region(x, x - 1);
            let mut mask = Mask::default();
            for i in [0, 63, 64, 65, 511, 987, 1023]
                .into_iter()
                .chain((0..90).map(|_| random() % 1024))
            {
                mask.set(i, true);
            }
            chunks.extend(mask.indices().map(|i| packed(r.chunk(i))));
            regions.insert(r, mask);
        }
        let mut index = Index::default();
        for family in ["a", "b", "mod:c"] {
            let graph = index.families.entry(family.into()).or_default();
            for _ in 0..chunks.len() {
                let a = chunks[random() % chunks.len()];
                let b = chunks[random() % chunks.len()];
                graph.references.push((a, b));
                if random() % 6 == 0 {
                    graph.starts.insert(b);
                }
            }
        }
        for trial in 0..32 {
            let mut seed = Selection {
                inverted: trial % 2 == 1,
                ..Default::default()
            };
            for _ in 0..(1 + trial * 5) {
                let pos = chunks[random() % chunks.len()];
                seed.set(pos as i32, (pos >> 32) as i32, !seed.inverted);
            }
            seed.set(5000, -5000, !seed.inverted);
            let progress = Progress::default();
            let expected = index.clone().expand(&seed, &progress)?;
            assert_eq!(
                index.clone().connected(&regions, &seed, &progress)?,
                expected
            );
        }
        Ok(())
    }

    // The benchmark isolates graph expansion. Input creation, NBT decoding
    // and the independent result check stay outside the timed part.
    #[test]
    #[ignore]
    fn time_connected_structures() -> Result<()> {
        let old = std::env::var_os("MCA_OLD_GRAPH").is_some();
        let sparse = std::env::var_os("MCA_SPARSE_GRAPH").is_some();
        let mut regions = BTreeMap::<Region, Mask>::new();
        let mut seed = Selection::default();
        let mut index = Index::default();
        let family = index.families.entry("village".into()).or_default();
        let mut expected = Selection::default();
        // Each cluster has eight chunks. The first connects to the previous
        // cluster as well. Leave alternate rows completely unselected.
        for z in -512..512 {
            for x in -512..512 {
                let (region, i) = Region::at(x, z);
                regions.entry(region).or_default().set(i, true);
                if sparse && z.rem_euclid(32) != 0 {
                    continue;
                }
                let here = packed((x, z));
                let start = packed((x & !7, z));
                if here == start {
                    family.starts.insert(here);
                } else {
                    family.references.push((here, start));
                }
                if x % 8 == 0 && x > -512 {
                    family.references.push((here, packed((x - 8, z))));
                }
                if z & 1 == 0 {
                    expected.set(x, z, true);
                    if x == -511 {
                        seed.set(x, z, true);
                    }
                }
            }
        }
        let progress = Progress::default();
        let t = Instant::now();
        let output = if old {
            index.expand(&seed, &progress)?
        } else {
            index.connected(&regions, &seed, &progress)?
        };
        println!(
            "Prior={old} elapsed={:.3} ms",
            t.elapsed().as_secs_f64() * 1000.
        );
        assert_eq!(output, expected);
        // Keep the process alive for the parent to read the peak working set.
        std::thread::sleep(std::time::Duration::from_millis(40));
        Ok(())
    }
}
