//! Expand a selection along verified structure references. Read every
//! generated terrain record once, including starts in proto-chunks.
//! Nothing here can apply an edit or silently broaden an existing edit.
#[path = "structure_components.rs"]
mod components;
#[path = "structure_pieces.rs"]
mod pieces;

use super::{StructureTags, canonical, packed};
use crate::{
    query::Progress,
    region::Reader,
    selection::{Region, Selection},
    world::World,
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
struct Family {
    starts: HashSet<i64>,
    references: Vec<(i64, i64)>,
}
#[derive(Default)]
#[cfg_attr(test, derive(Clone))]
struct Index {
    families: BTreeMap<String, Family>,
    pieces: Vec<pieces::Piece>,
}

fn check(progress: &Progress) -> Result<()> {
    ensure!(!progress.cancelled(), "Structure scan cancelled");
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    References,
    ReferencesAndPieces,
}

impl Index {
    fn start(&mut self, name: &str, id: Option<&str>, here: i64) -> bool {
        if !super::active_start(id) {
            return false;
        }
        // Join on the container key. Different variants can share an ID.
        self.families
            .entry(canonical(name))
            .or_default()
            .starts
            .insert(here);
        true
    }

    fn add(&mut self, data: &[u8], here: i64, coverage: Coverage) -> Result<()> {
        let tags = StructureTags::read(data, true, true)?;
        let first = self.pieces.len();
        for (key, start) in tags.starts {
            let active = self.start(&key, start.id.as_deref(), here);
            if coverage == Coverage::ReferencesAndPieces {
                // Only decode each start, never the surrounding terrain.
                let detail: pieces::DetailedStart = fastnbt::from_bytes(start.bytes)
                    .with_context(|| format!("Invalid start in {key}"))?;
                if active {
                    detail
                        .append(here, &mut self.pieces)
                        .with_context(|| format!("Invalid pieces in {key}"))?;
                }
            }
        }
        // Multiple pieces stacked vertically often share a footprint.
        self.pieces[first..].sort_unstable();
        for (name, refs) in tags.references {
            if refs.is_empty() {
                continue;
            }
            let pairs = &mut self
                .families
                .entry(canonical(&name))
                .or_default()
                .references;
            // Identical packed IDs are adjacent in an ordered array. The
            // byte order need not match signed order to identify runs.
            let links = refs
                .chunk_by(|a, b| a == b)
                .map(|run| i64::from_be_bytes(run[0]))
                .filter(|&to| to != here);
            if refs.is_sorted() {
                pairs.extend(links.map(|to| (here, to)));
            } else {
                let mut ids: Vec<_> = links.collect();
                ids.sort_unstable();
                ids.dedup();
                pairs.extend(ids.into_iter().map(|to| (here, to)));
            }
        }
        Ok(())
    }

    fn region(world: &World, r: Region, progress: &Progress, coverage: Coverage) -> Result<Self> {
        check(progress)?;
        let mut index = Self::default();
        let mut file = Reader::open(&world.layers.region, r)?;
        ensure!(
            file.mask == world.regions[&r],
            "Region changed. Reload the world first."
        );
        let (mut buf, mut data) = (Vec::new(), Vec::new());
        for slot in file.scan_order(file.mask) {
            check(progress)?;
            let (_, bytes) = file.decode_view(slot, &mut buf, &mut data)?;
            index
                .add(bytes, packed(r.chunk(slot)), coverage)
                .with_context(|| format!("Invalid structures in slot {slot}"))?;
        }
        index.pieces.dedup();
        progress.finish_region();
        Ok(index)
    }
    fn merge(mut self, mut other: Self) -> Self {
        self.pieces.append(&mut other.pieces);
        for (key, mut family) in other.families {
            let dest = self.families.entry(key).or_default();
            dest.starts.extend(family.starts);
            dest.references.append(&mut family.references);
        }
        self
    }
    // Sparse inputs use a compact edge list, which also serves as a
    // reference traversal for the dense component algorithm.
    fn expand(self, seed: Selection, progress: &Progress) -> Result<Selection> {
        let mut edges = Vec::new();
        for family in self.families.into_values() {
            check(progress)?;
            // A dangling reference must not pull an unrelated chunk into
            // the selection, even if another structure starts there.
            for (i, (from, to)) in family.references.into_iter().enumerate() {
                if i % 4096 == 0 {
                    check(progress)?;
                }
                if family.starts.contains(&to) {
                    edges.extend([(from, to), (to, from)]);
                }
            }
        }
        check(progress)?;
        edges.par_sort_unstable();
        edges.dedup();
        check(progress)?;
        let mut frontier = Vec::new();
        // Adjacent entries with the same source form one adjacency list.
        // Keep the graph flat and use the result mask as the visited set.
        for group in edges.chunk_by(|a, b| a.0 == b.0) {
            let from = group[0].0;
            if seed.contains(from as i32, (from >> 32) as i32) {
                frontier.push(from);
            }
        }
        let mut selected = seed;
        while let Some(chunk) = frontier.pop() {
            check(progress)?;
            let first = edges.partition_point(|e| e.0 < chunk);
            for &(from, to) in &edges[first..] {
                if from != chunk {
                    break;
                }
                let (x, z) = (to as i32, (to >> 32) as i32);
                if !selected.contains(x, z) {
                    selected.set(x, z, true);
                    frontier.push(to);
                }
            }
        }
        check(progress)?;
        Ok(selected)
    }
}

/// Return the original mask plus the connected components it touches.
/// No assumptions about a structure's radius or bounding boxes are needed.
pub fn include_connected(
    world: &World,
    seed: &Selection,
    progress: &Progress,
) -> Result<Selection> {
    Coverage::References.expand(world, seed, progress)
}

impl Coverage {
    pub fn expand(self, world: &World, seed: &Selection, progress: &Progress) -> Result<Selection> {
        StructureRule::Include(self).apply(world, seed.clone(), progress)
    }
}

#[derive(Clone, Copy)]
pub enum StructureRule {
    Include(Coverage),
    ExcludePartial,
}

impl StructureRule {
    /// Work on the caller's private mask. Excluding a partial structure is
    /// the complement of expanding from the unselected chunks. Toggling
    /// the default costs one bit even when the world spans millions of slots.
    pub fn apply(
        self,
        world: &World,
        mut seed: Selection,
        progress: &Progress,
    ) -> Result<Selection> {
        let check_source = || world.check_revision_while(|| check(progress));
        check_source()?;
        let count = world.count_selected(&seed);
        if count == 0 || count == world.count {
            return Ok(seed);
        }
        let coverage = match self {
            Self::Include(coverage) => coverage,
            Self::ExcludePartial => {
                seed.inverted = !seed.inverted;
                Coverage::ReferencesAndPieces
            }
        };
        let index = world
            .regions
            .par_iter()
            .map(|(&r, _)| {
                Index::region(world, r, progress, coverage)
                    .with_context(|| format!("Reading {}", r.name()))
            })
            .try_reduce(Index::default, |a, b| Ok(a.merge(b)))?;
        let mut result = index.connected(&world.regions, seed, progress)?;
        if matches!(self, Self::ExcludePartial) {
            result.inverted = !result.inverted;
        }
        check_source()?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::region::{Writer, encode};
    use fastnbt::{LongArray, Value, nbt};
    fn record(tags: Value) -> Result<Vec<u8>> {
        encode(&fastnbt::to_bytes(&tags)?)
    }

    #[test]
    fn ordered_and_interleaved_references_keep_the_same_unique_nonlocal_links() -> Result<()> {
        for refs in [
            vec![0_i64, 1, 1, 3, 3, -1, -1],
            vec![3_i64, 1, -1, 1, 3, 0, -1],
        ] {
            let bytes = fastnbt::to_bytes(&nbt!({"structures":{"References":{
                "Mineshaft":LongArray::new(refs)
            }}}))?;
            let mut index = Index::default();
            index.add(&bytes, 0, Coverage::References)?;
            let links = &mut index.families.get_mut("mineshaft").unwrap().references;
            links.sort_unstable();
            assert_eq!(links.as_slice(), [(0, -1), (0, 1), (0, 3)]);
        }
        Ok(())
    }

    #[test]
    fn follows_overlapping_starts_across_negative_coordinates_and_legacy_layers() -> Result<()> {
        // The village spans A, B and C. The stronghold spans C and D.
        // E references an invalid start. F points to the wrong structure.
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("region");
        std::fs::create_dir(&dir)?;
        let a = packed((-1, -1));
        let c = packed((1, 0));
        let mut negative = Writer::create(&dir.join(Region(-1, -1).name()))?;
        negative.push(
            1023,
            1,
            &record(nbt!({"Level":{"Structures":{"Starts":{
                "Village":{"id":"Village"},"Fortress":{"id":"INVALID"}
            }}}}))?,
        )?;
        negative.finish()?;
        let mut positive = Writer::create(&dir.join(Region(0, 0).name()))?;
        let records = [
            nbt!({"structures":{"References":{"minecraft:village":LongArray::new(vec![a,a])}}}),
            nbt!({"structures":{"starts":{"stronghold":{"id":"minecraft:stronghold"}},"References":{"Village":LongArray::new(vec![a])}}}),
            nbt!({"structures":{"references":{"minecraft:stronghold":LongArray::new(vec![c])}}}),
            nbt!({"structures":{"References":{"Fortress":LongArray::new(vec![a])}}}),
            nbt!({"structures":{"References":{"mod:village":LongArray::new(vec![a])}}}),
        ];
        for (slot, tags) in records.into_iter().enumerate() {
            positive.push(slot, 1, &record(tags)?)?;
        }
        positive.finish()?;
        let w = World::open(tmp.path())?;
        let mut expected = Selection::default();
        for (x, z) in [(-1, -1), (0, 0), (1, 0), (2, 0)] {
            expected.set(x, z, true);
        }
        for (x, z) in [(-1, -1), (0, 0), (1, 0), (2, 0)] {
            let mut seed = Selection::default();
            seed.set(x, z, true);
            let track = Progress::default();
            assert_eq!(include_connected(&w, &seed, &track)?, expected);
            assert_eq!(track.completed(), 2);
        }
        let mut inverted = expected.clone();
        inverted.inverted = true;
        assert_eq!(
            include_connected(&w, &inverted, &Progress::default())?,
            inverted
        );
        inverted.set(2, 0, true);
        let all = include_connected(&w, &inverted, &Progress::default())?;
        assert!(all.inverted && all.regions.is_empty());
        let cancelled = Progress::default();
        cancelled.cancel();
        assert!(include_connected(&w, &expected, &cancelled).is_err());
        Ok(())
    }

    #[test]
    fn invalid_reference_type_aborts_before_changing_the_selection() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("region");
        std::fs::create_dir(&dir)?;
        let mut writer = Writer::create(&dir.join(Region(0, 0).name()))?;
        writer.push(
            0,
            1,
            &record(nbt!({"structures":{"References":{"village":"not a long array"}}}))?,
        )?;
        writer.push(1, 1, &record(nbt!({}))?)?;
        writer.finish()?;
        let world = World::open(tmp.path())?;
        let mut seed = Selection::default();
        seed.set(1, 0, true);
        let result = include_connected(&world, &seed, &Progress::default());
        assert!(result.is_err());
        assert_eq!(world.count_selected(&seed), 1);
        Ok(())
    }

    #[test]
    fn pieces_link_both_ways_and_leave_gaps_between_children() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("region");
        std::fs::create_dir(&dir)?;
        let mut negative = Writer::create(&dir.join(Region(-1, -1).name()))?;
        let start = nbt!({"Level":{"Structures":{"Starts":{
            "Fortress":{"id":"Fortress","BB":[I;-16,0,-16,63,15,15],"Children":[
                {"BB":[I;-1,0,-1,15,1,15]},
                {"BB":[I;32,0,0,47,1,15]},
                {"BB":[I;32,2,0,47,3,15]}
            ]},
            "Village":{"id":"INVALID","BB":[I;0,0,0,64,1,15]}
        }}}});
        negative.push(1023, 1, &record(start)?)?;
        negative.finish()?;
        let mut positive = Writer::create(&dir.join(Region(0, 0).name()))?;
        let links =
            nbt!({"structures":{"References":{"fortress":LongArray::new(vec![packed((-1,-1))])}}});
        let other = nbt!({"structures":{"starts":{"test":{"id":"test","BB":[I;32,0,0,47,1,15]}}}});
        for (slot, chunk) in [nbt!({}), nbt!({}), nbt!({}), links, other]
            .into_iter()
            .enumerate()
        {
            positive.push(slot, 1, &record(chunk)?)?;
        }
        positive.finish()?;
        let world = World::open(tmp.path())?;
        let group = [(-1, -1), (0, 0), (2, 0), (3, 0), (4, 0)];
        let mut expected = Selection::default();
        for (x, z) in group {
            expected.set(x, z, true);
        }
        let scan = Coverage::ReferencesAndPieces;
        for (x, z) in group {
            let mut seed = Selection::default();
            seed.set(x, z, true);
            assert_eq!(scan.expand(&world, &seed, &Progress::default())?, expected);
        }
        let mut inverse = Selection {
            inverted: true,
            ..Selection::default()
        };
        for (x, z) in [(1, 0), (0, 0), (-1, -1), (2, 0), (3, 0)] {
            inverse.set(x, z, false);
        }
        let result = scan.expand(&world, &inverse, &Progress::default())?;
        assert!(result.inverted && !result.contains(1, 0));
        assert!(group.iter().all(|&(x, z)| result.contains(x, z)));
        assert_eq!(world.count_selected(&result), 5);
        let mut seed = Selection::default();
        seed.set(2, 0, true);
        assert_eq!(
            include_connected(&world, &seed, &Progress::default())?,
            seed
        );
        let protect =
            |seed| StructureRule::ExcludePartial.apply(&world, seed, &Progress::default());
        // All or none of this component must survive. Check each missing
        // member in ordinary and inverted CSVs, including a negative region.
        assert_eq!(protect(expected.clone())?, expected);
        for (x, z) in group {
            let mut partial = expected.clone();
            partial.set(x, z, false);
            partial.set(1, 0, true);
            partial.set(999, -98, true); // unrelated vacant CSV position
            let clean = protect(partial)?;
            assert!(clean.contains(1, 0) && clean.contains(999, -98));
            assert_eq!(world.count_selected(&clean), 1);
            assert_eq!(protect(clean.clone())?, clean);

            let mut outside = Selection {
                inverted: true,
                ..Selection::default()
            };
            outside.set(x, z, false);
            let clean = protect(outside)?;
            assert!(clean.inverted && clean.contains(1, 0));
            assert!(group.iter().all(|&(x, z)| !clean.contains(x, z)));
        }
        let cancelled = Progress::default();
        cancelled.cancel();
        assert!(
            StructureRule::ExcludePartial
                .apply(&world, expected.clone(), &cancelled)
                .is_err()
        );
        std::fs::write(dir.join("c.99.99.mcc"), b"added during scan")?;
        assert!(protect(expected).is_err());
        Ok(())
    }

    #[test]
    fn malformed_pieces_fail_only_the_opt_in_selection() -> Result<()> {
        for child in [
            nbt!({}),
            nbt!({"BB":[I;0,1,2]}),
            nbt!({"BB":[I;9,1,2,0,3,4]}),
        ] {
            let bytes = fastnbt::to_bytes(&nbt!({"structures":{"starts":{
                "a":{"id":"a","Children":[child]}
            }}}))?;
            let mut index = Index::default();
            index.add(&bytes, 0, Coverage::References)?;
            assert!(index.add(&bytes, 0, Coverage::ReferencesAndPieces).is_err());
        }
        Ok(())
    }
}
